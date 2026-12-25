//! rf#1071 AC4-8 offline-render verification harness for the real ABI
//! VST3 `test_stateful`/`test_fault` fixtures, served out-of-process by
//! `ruviform-plugin-test-vst3-l1-runner`.
//!
//! The test is `#[ignore]`-gated and feature-gated like the other L1
//! suites: `mise run test-l1-real-plugin` builds the fixture cdylib and
//! runner deterministically, then selects this target with `--ignored`.
//! Missing artifacts are explicit machine-readable `Fail` outcomes,
//! never silent skips.
//!
//! ## Attestation phasing and failure matrix
//!
//! `PreparedRender` correctly refuses a node whose offline support is
//! not `Verified`, while positive evidence exists only after a render.
//! The harness therefore separates a test-local *provisional measurement*
//! input from the final attestation record. Only when the measurement
//! render matches the independent oracle bit-for-bit does the harness
//! mint the final scoped attestation and run a fresh confirmation render
//! through the production scan/load/instantiate/activate/start/attach/
//! graph/render path. The same lane then records the AC8 outcome matrix:
//! split verification failure, missing-input validation, scope mismatch,
//! and in-band fault-injected crash/timeout cases. Negative outcomes are
//! `Fail`/`NotRun`/`Unsupported` as applicable and never collapse into a
//! positive `Verified` result.

#![cfg(feature = "l1-runner")]

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio::render::{
    FeedContext, InputFeeder, OutputFacts, PreparedRender, RenderOutput, RenderSpec,
    RenderTransport, StagedCommand, TailSpec, render,
};
use ruviform_audio::typed::{
    CompilerConfig, DEFAULT_ALIGNMENT, NodeEvent, OfflineRenderSupport, Slot,
};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, OfflineCaptureMode, OfflineCaptureProvenance, OfflineCaptureTokenOutcome,
    OfflineHostMode, OfflineInitialStateSource, OfflinePluginAbi, OfflinePluginArtifact,
    OfflineRenderAttestation, OfflineRenderCaptureEvidence, OfflineRenderCaptureScope,
    OfflineRenderEvidenceRef, OfflineRenderScope, PluginNodeFactory,
    attach_with_offline_attestation,
};
use ruviform_exec::{CancellationToken, Progress};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeKind, PortDef, PortFormat, PortId, PortRef, Validator,
};
use ruviform_io_file::{
    Durability, PublishFailure, PublishMode, PublishOptions, PublishReceipt, SealedFile, StagedFile,
};
use ruviform_media_core::{
    BlockContract, DeliveryPolicy, EngineFrame, InBlockTransportSupport, MediaTime, PlanGeneration,
    ScheduleBudget, ScheduledEvent, TimeBase, TransportCommand, TransportPlan,
    TransportPlanBuilder, TransportScheduler,
};
use ruviform_media_io::{Encoder, Error as MediaError, Frame, Muxer, Packet, StreamInfo};
use ruviform_plugin_core::{
    BusDescriptor, BusDirection, BusRole, EventKind, LifecycleState, ParamEvent, ParamId,
    ParamValue, PluginDescriptor, ProcessConfig, StateCaptureAgreementCapability, StateCaptureMode,
    StateCaptureProvenance,
};
use ruviform_plugin_host::{
    ChildExit, DiagnosticQuery, EndpointBounds, FailureCause, HostCommand, HostError,
    HostNotification, HostReply, OutOfProcessIsolation, OutOfProcessSpec, PluginHandle, PluginHost,
};

const RATE: u32 = 48_000;
const FRAMES: usize = 8_192;
const FRAMES_U32: u32 = 8_192;
const RANGE_START: u64 = 0;
const RANGE_LEN: u64 = 4_096;
const RANGE_END: u64 = RANGE_START + RANGE_LEN;
const TAIL_FRAMES: u64 = 4_096;
const TOTAL_EMITTED: u64 = RANGE_LEN + TAIL_FRAMES;
const LOOKAHEAD_BLOCKS: u32 = 64;
const L1_LATENCY: u32 = LOOKAHEAD_BLOCKS * FRAMES_U32;
const JOB_END: u64 = RANGE_END + TAIL_FRAMES + L1_LATENCY as u64;
const ORACLE_NAME: &str = "rf1071-stateful-gain-oracle-v1";
const OUTCOME_SCHEMA: &str = "rf1071-offline-outcome/5";
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);
const HANG_COMMAND_TIMEOUT: Duration = Duration::from_millis(500);

fn abi_name() -> &'static str {
    "vst3"
}

fn offline_abi() -> OfflinePluginAbi {
    OfflinePluginAbi::Vst3
}

fn adapter_revision() -> &'static str {
    ruviform_plugin_vst3::host::ADAPTER_REVISION
}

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

fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_test_vst3{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

fn cid_hex(uid: vst3::Steinberg::TUID) -> &'static str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for &byte in &uid {
        let byte = byte.cast_unsigned();
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    String::leak(out)
}

fn expected_id() -> &'static str {
    cid_hex(vst3::uid(
        0x8D2F_6B94,
        0xA1C5_3E07,
        0xF4B8_9D26,
        0xC7E3_5A81,
    ))
}

fn expected_fault_id() -> &'static str {
    cid_hex(vst3::uid(
        0x7C3A_91E4,
        0x5F2B_8D61,
        0xA4E7_0C93,
        0xD8B5_6F2A,
    ))
}

fn expected_descriptor() -> PluginDescriptor {
    PluginDescriptor {
        id: expected_id(),
        name: "test_stateful",
        vendor: "Ruviform Test",
        version: "0.0.0",
        features: &["Fx"],
    }
}

fn expected_fault_descriptor() -> PluginDescriptor {
    PluginDescriptor {
        id: expected_fault_id(),
        name: "test_fault",
        vendor: "Ruviform Test",
        version: "0.0.0",
        features: &["Fx"],
    }
}

fn runner_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-test-vst3-l1-runner"))
}

fn runner_program() -> OsString {
    let path = runner_path();
    assert!(
        path.is_file(),
        "L1 runner missing at {} — `mise run test-l1-real-plugin` builds it",
        path.display()
    );
    path.into_os_string()
}

fn fixture_path() -> PathBuf {
    runner_path()
        .parent()
        .expect("the runner lives under target/<profile>/")
        .join(fixture_lib_name())
}

fn rate() -> SampleRate {
    SampleRate::new(RATE).unwrap()
}

fn frame_base() -> TimeBase {
    rate().time_base()
}

fn config() -> ProcessConfig {
    ProcessConfig::new(rate(), 1, FRAMES_U32).unwrap()
}

fn fmt() -> AudioFormat {
    AudioFormat {
        sample_rate: rate(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

fn attach_config() -> AttachConfig {
    AttachConfig {
        buses: BUSES.to_vec(),
        port_format: fmt(),
        bounds: EndpointBounds {
            max_frames: FRAMES_U32,
            channels: 2,
        },
        process_config: config(),
        frame_base: frame_base(),
        policy: DeliveryPolicy::Exact,
        budget: ScheduleBudget::default(),
        input: None,
    }
}

fn instantiate(host: &mut PluginHost, plugin_id: &str) -> PluginHandle {
    match host.execute(HostCommand::Instantiate {
        plugin_id: plugin_id.to_owned(),
    }) {
        Ok(HostReply::Instantiated { handle }) => handle,
        Err(HostError::SpawnFailed {
            cause,
            diagnostics_id,
        }) => {
            let query = host.diagnostics_query(diagnostics_id);
            if let DiagnosticQuery::Found(record) = &query {
                eprintln!("diagnostics record: {record:#?}");
                eprintln!(
                    "child stderr (lossy): {}",
                    String::from_utf8_lossy(&record.stderr.bytes)
                );
            } else {
                eprintln!("diagnostics query result: {query:?}");
            }
            panic!("instantiate SpawnFailed: cause={cause:?} diagnostics_id={diagnostics_id}");
        }
        other => panic!("unexpected instantiate reply: {other:?}"),
    }
}

fn component_gain(blob: &[u8]) -> f64 {
    assert_eq!(blob.len(), 48, "two 20-byte payloads + two u32 lengths");
    assert_eq!(&blob[0..4], &20_u32.to_le_bytes());
    assert_eq!(&blob[4..8], b"RFST");
    assert_eq!(&blob[24..28], &20_u32.to_le_bytes());
    assert_eq!(&blob[28..32], b"RFST");
    f64::from_le_bytes(blob[12..20].try_into().unwrap())
}

// ---------------------------------------------------------------------------
// Dependency-free SHA-256 for test-scoped canonical digests and artifact ids.
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

#[expect(
    clippy::many_single_char_names,
    reason = "SHA-256 round variables use the specification names"
)]
fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = [
        0x6a09_e667_u32,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    let (chunks, _) = padded.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0_u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let j = i * 4;
            *word = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        write!(out, "{word:08x}").unwrap();
    }
    out
}

// ---------------------------------------------------------------------------
// Render capture plumbing, copied in spirit from ruviform-audio's test-local
// CaptureEncoder/NullMuxer. Production output surfaces are not changed.
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq)]
struct InputProgram {
    position_coefficient: usize,
    channel_coefficient: usize,
    modulus: usize,
    scale: f32,
    offset: f32,
}

impl InputProgram {
    fn sample(self, channel: usize, position: usize) -> f32 {
        let bucket = u8::try_from(
            (position * self.position_coefficient + channel * self.channel_coefficient)
                % self.modulus,
        )
        .unwrap();
        #[expect(clippy::cast_precision_loss)]
        let modulus = self.modulus as f32;
        (f32::from(bucket) / modulus) * self.scale + self.offset
    }
}

const INPUT_PROGRAM: InputProgram = InputProgram {
    position_coefficient: 7,
    channel_coefficient: 31,
    modulus: 97,
    scale: 1.5,
    offset: -0.75,
};

fn input_sample(channel: usize, position: usize) -> f32 {
    INPUT_PROGRAM.sample(channel, position)
}

struct SignalFeeder {
    program: InputProgram,
}

impl SignalFeeder {
    const fn new(program: InputProgram) -> Self {
        Self { program }
    }
}

impl InputFeeder for SignalFeeder {
    fn feed(&mut self, _port: PortId, ctx: &FeedContext, slot: &mut Slot) {
        let pos = usize::try_from(ctx.position_ticks.max(0)).unwrap_or(0);
        for ch in 0..usize::from(slot.channels) {
            let Some(plane) = slot.data.channel_mut(ch) else {
                continue;
            };
            for (j, dst) in plane[..ctx.frames].iter_mut().enumerate() {
                *dst = self.program.sample(ch, pos + j);
            }
        }
    }
}

#[derive(Default)]
struct Captured {
    planes: Vec<Vec<f32>>,
    runs: Vec<(i64, usize)>,
}

struct CaptureEncoder {
    out: Arc<Mutex<Captured>>,
}

impl Encoder for CaptureEncoder {
    fn send_frame(&mut self, frame: Frame) -> ruviform_media_io::Result<()> {
        if let Frame::Audio(audio) = frame {
            let mut out = self.out.lock().unwrap();
            let buffer = audio.buffer();
            if out.planes.is_empty() {
                out.planes = vec![Vec::new(); buffer.channels()];
            }
            out.runs.push((audio.pts().time.value(), buffer.frames()));
            for (ch, plane) in out.planes.iter_mut().enumerate() {
                plane.extend_from_slice(buffer.channel(ch).unwrap());
            }
        }
        Ok(())
    }

    fn receive_packet(&mut self) -> ruviform_media_io::Result<Option<Packet>> {
        Ok(None)
    }
}

struct NullMuxer {
    streams: Vec<StreamInfo>,
}

impl Muxer for NullMuxer {
    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    fn write_packet(&mut self, _packet: Packet) -> ruviform_media_io::Result<()> {
        Ok(())
    }

    fn finish(&mut self) -> ruviform_media_io::Result<()> {
        Ok(())
    }
}

#[expect(clippy::unnecessary_wraps, reason = "driver constructor bound")]
fn null_muxer(_staged: &mut StagedFile) -> Result<Box<dyn Muxer + '_>, MediaError> {
    Ok(Box::new(NullMuxer {
        streams: Vec::new(),
    }))
}

type VerifyFn = fn(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>;
type MuxerCtor = for<'a> fn(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>;
type PublishFn = fn(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>;

fn capture_output(
    dest: &Path,
    captured: Arc<Mutex<Captured>>,
) -> RenderOutput<MuxerCtor, VerifyFn, PublishFn> {
    RenderOutput {
        staged: StagedFile::create(dest).expect("staged file"),
        make_muxer: null_muxer,
        encoder: Box::new(CaptureEncoder { out: captured }),
        publish_options: PublishOptions::new(
            PublishMode::CreateNew,
            Durability::FileAndDirectorySync,
        ),
        verify: None,
        publish: SealedFile::publish,
    }
}

fn no_events(_: &ScheduledEvent<u8>, _: u64) -> Option<NodeEvent> {
    None
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> (Self, PathBuf) {
        let dir = ruviform_test_support::test_tmp_dir().join(format!(
            "rvf-rf1071-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out.bin");
        (Self(dir), dest)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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

// ---------------------------------------------------------------------------
// Harness implementation.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct GainEvent {
    frame: u64,
    sequence: u64,
    normalized: f64,
}

const GAIN_EVENTS: [GainEvent; 3] = [
    GainEvent {
        frame: 137,
        sequence: 0,
        normalized: 0.375,
    },
    GainEvent {
        frame: 2_048,
        sequence: 1,
        normalized: 0.875,
    },
    GainEvent {
        frame: 5_000,
        sequence: 2,
        normalized: 0.5,
    },
];

fn gain_events() -> Vec<GainEvent> {
    // Events are programmed in absolute transport frames inside the
    // emitted window. The first event is after frame zero, so the first
    // measured frames still exercise the documented default initial gain.
    let base = RANGE_START;
    GAIN_EVENTS
        .into_iter()
        .map(|mut event| {
            event.frame += base;
            event
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FaultInjection {
    Abort,
    Exit { code: u32 },
    Hang,
}

impl FaultInjection {
    fn label(self) -> &'static str {
        match self {
            Self::Abort => "crash_abort",
            Self::Exit { .. } => "crash_exit",
            Self::Hang => "timeout_hang",
        }
    }

    fn failure_kind(self) -> &'static str {
        match self {
            Self::Abort => "plugin_crash_abort",
            Self::Exit { .. } => "plugin_crash_exit",
            Self::Hang => "plugin_timeout_hang",
        }
    }

    fn plain_value(self) -> f64 {
        match self {
            // Centered inside each unit band so normalized conversion
            // never depends on a band-edge rounding decision.
            Self::Abort => 1.5,
            Self::Exit { code } => 2.0 + f64::from(code) / 100.0,
            Self::Hang => 3.5,
        }
    }

    fn normalized(self) -> f64 {
        self.plain_value() / 9.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CaseProgram {
    Gain,
    Fault(FaultInjection),
}

impl CaseProgram {
    fn injection_label(self) -> &'static str {
        match self {
            Self::Gain => "none",
            Self::Fault(fault) => fault.label(),
        }
    }

    fn fault(self) -> Option<FaultInjection> {
        match self {
            Self::Gain => None,
            Self::Fault(fault) => Some(fault),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct RenderProgramSpec {
    sample_rate: SampleRate,
    layout: ChannelLayout,
    range_start: u64,
    range_end: u64,
    tail: TailSpec,
    job_start: u64,
    job_end: u64,
    callback_chunk: u32,
}

impl RenderProgramSpec {
    fn new(callback_chunk: u32) -> Self {
        Self {
            sample_rate: rate(),
            layout: ChannelLayout::Stereo,
            range_start: RANGE_START,
            range_end: RANGE_END,
            tail: TailSpec::Known(TAIL_FRAMES),
            job_start: 0,
            job_end: JOB_END,
            callback_chunk,
        }
    }

    fn from_render_spec(spec: &RenderSpec) -> Self {
        Self {
            sample_rate: spec.sample_rate,
            layout: spec.layout,
            range_start: spec.range_start,
            range_end: spec.range_end,
            tail: spec.tail,
            job_start: spec.job_start,
            job_end: spec.job_end,
            callback_chunk: spec.callback_chunk,
        }
    }

    fn render_spec(self, output_port: PortId) -> RenderSpec {
        RenderSpec {
            sample_rate: self.sample_rate,
            layout: self.layout,
            output_port,
            range_start: self.range_start,
            range_end: self.range_end,
            tail: self.tail,
            job_start: self.job_start,
            job_end: self.job_end,
            callback_chunk: self.callback_chunk,
        }
    }
}

fn build_render_transport() -> RenderTransport<u8> {
    let mut transport = RenderTransport::<u8> {
        scheduler: TransportScheduler::new(
            frame_base(),
            BlockContract::new(1, FRAMES_U32, InBlockTransportSupport::Unknown),
            DeliveryPolicy::Exact,
            ScheduleBudget::default(),
        ),
        commands: Vec::new(),
        plans: Vec::new(),
    };
    let epoch = transport.scheduler.epoch();
    transport.commands.push(StagedCommand {
        command: TransportCommand::Play,
        due: EngineFrame::new(epoch, 0),
    });
    transport
}

const NODE_CONTROL_PLAY_FRAME: u64 = 0;

fn build_event_plan(
    program: CaseProgram,
    mismatch_first_event: bool,
) -> Arc<TransportPlan<EventKind>> {
    let mut builder = TransportPlanBuilder::<EventKind>::new(frame_base(), PlanGeneration::new(1));
    match program {
        CaseProgram::Gain => {
            for ev in gain_events() {
                let frame = ev.frame + u64::from(mismatch_first_event && ev.sequence == 0);
                builder
                    .event(
                        MediaTime::new(i64::try_from(frame).unwrap(), frame_base()),
                        ev.sequence,
                        EventKind::ParamValue(ParamEvent {
                            param_id: ParamId(0),
                            value: ParamValue::new(ev.normalized).unwrap(),
                        }),
                    )
                    .unwrap();
            }
        }
        CaseProgram::Fault(fault) => {
            // Frame 1 is inside the first rendered physical block. The
            // fixture executes the armed fault at the end of whichever
            // block carries this event, so the crash/hang is a render-time
            // process-block event rather than a post-render external kill.
            let frame = if mismatch_first_event { 2 } else { 1 };
            builder
                .event(
                    MediaTime::new(frame, frame_base()),
                    0,
                    EventKind::ParamValue(ParamEvent {
                        param_id: ParamId(0),
                        value: ParamValue::new(fault.normalized()).unwrap(),
                    }),
                )
                .unwrap();
        }
    }
    Arc::new(builder.build())
}

fn event_plan(program: CaseProgram) -> Arc<TransportPlan<EventKind>> {
    build_event_plan(program, false)
}

fn mismatched_event_plan(program: CaseProgram) -> Arc<TransportPlan<EventKind>> {
    build_event_plan(program, true)
}

fn canonical_time_base(base: TimeBase) -> String {
    format!("{}:{}", base.numerator(), base.denominator())
}

fn canonical_media_time(time: MediaTime) -> String {
    format!("{}@{}", time.value(), canonical_time_base(time.base()))
}

fn canonical_tail(tail: TailSpec) -> Option<String> {
    match tail {
        TailSpec::None => Some("None".to_owned()),
        TailSpec::Known(frames) => Some(format!("Known({frames})")),
        TailSpec::Estimated(frames) => Some(format!("Estimated({frames})")),
        _ => None,
    }
}

fn canonical_input_program(program: InputProgram) -> String {
    format!(
        "input=(position_coefficient={},channel_coefficient={},modulus={},scale_bits=0x{:08x},offset_bits=0x{:08x})",
        program.position_coefficient,
        program.channel_coefficient,
        program.modulus,
        program.scale.to_bits(),
        program.offset.to_bits()
    )
}

fn canonical_transport_command(staged: &StagedCommand) -> Option<String> {
    let command = match staged.command {
        TransportCommand::Play => "play".to_owned(),
        TransportCommand::Pause => "pause".to_owned(),
        TransportCommand::Stop => "stop".to_owned(),
        TransportCommand::Seek(position) => {
            format!("seek({})", canonical_media_time(position))
        }
        TransportCommand::SetLoop(range) => {
            let duration = range.duration();
            format!(
                "set_loop(start={},duration={}@{})",
                canonical_media_time(range.start()),
                duration.value(),
                canonical_time_base(duration.base())
            )
        }
        TransportCommand::ClearLoop => "clear_loop".to_owned(),
        _ => return None,
    };
    Some(format!(
        "(command={command},due_epoch={},due_frame={})",
        staged.due.epoch().get(),
        staged.due.frame()
    ))
}

fn canonical_event_payload(payload: EventKind) -> Option<String> {
    match payload {
        EventKind::ParamValue(event) => Some(format!(
            "param(id={},normalized_bits=0x{:016x})",
            event.param_id.0,
            event.value.get().to_bits()
        )),
        // この harness の canonical program は parameter event専用である。
        // 未知または未対応のpayloadを別名へ潰さず、digest計算不能として
        // runtime gateをfail-closedにする。
        _ => None,
    }
}

fn canonical_transport_program(
    spec: RenderProgramSpec,
    commands: &[StagedCommand],
    event_plan: &TransportPlan<EventKind>,
    input: InputProgram,
) -> Option<String> {
    let tail = canonical_tail(spec.tail)?;
    let mut out = format!(
        "rf1071-transport-program-v2\nsample_rate={}\nlayout=(speaker_mask=0x{:08x},channels={})\nrange={}..{}\ntail={tail}\njob={}..{}\ncallback_chunk={}\n{}\nnode_control=(play_at_frame={NODE_CONTROL_PLAY_FRAME})\ninitial_gain_plain=1.0\ncommands=",
        spec.sample_rate.get(),
        spec.layout.speaker_mask().bits(),
        spec.layout.channels(),
        spec.range_start,
        spec.range_end,
        spec.job_start,
        spec.job_end,
        spec.callback_chunk,
        canonical_input_program(input),
    );
    for staged in commands {
        write!(out, "{}", canonical_transport_command(staged)?).unwrap();
    }
    write!(
        out,
        "\nevent_plan=(generation={},frame_base={},events=",
        event_plan.generation.get(),
        canonical_time_base(event_plan.frame_base)
    )
    .unwrap();
    for event in &event_plan.events {
        let payload = canonical_event_payload(event.payload)?;
        let transport_generation = event.transport_generation.map_or_else(
            || "none".to_owned(),
            |generation| generation.get().to_string(),
        );
        write!(
            out,
            "(ticks={},position={},sequence={},plan_generation={},transport_generation={},payload={})",
            event.position_ticks(),
            canonical_media_time(event.position),
            event.source_sequence,
            event.plan_generation.get(),
            transport_generation,
            payload
        )
        .unwrap();
    }
    out.push_str(")\n");
    Some(out)
}

fn transport_program_digest(
    spec: RenderProgramSpec,
    commands: &[StagedCommand],
    event_plan: &TransportPlan<EventKind>,
    input: InputProgram,
) -> Option<String> {
    canonical_transport_program(spec, commands, event_plan, input)
        .map(|program| sha256_hex(program.as_bytes()))
}

fn reference_transport_digest_with_mismatch(
    chunk: u32,
    program: CaseProgram,
    mismatch_first_event: bool,
) -> String {
    let transport = build_render_transport();
    let plan = build_event_plan(program, mismatch_first_event);
    transport_program_digest(
        RenderProgramSpec::new(chunk),
        &transport.commands,
        &plan,
        INPUT_PROGRAM,
    )
    .expect("the rf1071 canonical render program uses supported parameter events")
}

fn initial_state_digest(blob: &[u8]) -> String {
    sha256_hex(blob)
}

fn transport_digest(chunk: u32, program: CaseProgram) -> String {
    reference_transport_digest_with_mismatch(chunk, program, false)
}

fn mismatched_transport_digest(chunk: u32, program: CaseProgram) -> String {
    reference_transport_digest_with_mismatch(chunk, program, true)
}

fn assess_provenance(
    scope: &OfflineRenderScope,
    expected_instance_token: Option<&str>,
    provenance: &ruviform_plugin_core::PluginProvenance,
) -> ProvenanceOutcome {
    let descriptor_match = provenance.descriptor.value().map(|descriptor| {
        descriptor.id == scope.plugin_id && descriptor.version == scope.plugin_version
    });
    let expected_artifact = match &scope.artifact {
        OfflinePluginArtifact::BinarySha256(value)
        | OfflinePluginArtifact::FixtureVersion(value) => value.as_str(),
        // Future artifact kinds have no current harness oracle — compare as
        // unavailable rather than accidentally matching.
        _ => "",
    };
    let artifact_match = provenance
        .artifact
        .value()
        .map(|artifact| artifact.value() == expected_artifact);
    let abi_match = provenance.abi.value().map(|abi| abi == abi_name());
    let host_mode_match = provenance
        .host_mode
        .value()
        .map(|mode| matches!(mode, ruviform_plugin_core::PluginHostMode::OutOfProcess));
    let adapter_revision_match = provenance
        .adapter_revision
        .value()
        .map(|revision| revision == adapter_revision());
    let instance_binding_match = expected_instance_token.map(|expected| {
        provenance
            .instance
            .value()
            .is_some_and(|identity| identity.token == expected)
    });
    let mut missing = Vec::new();
    for (name, value) in [
        ("descriptor", descriptor_match),
        ("artifact", artifact_match),
        ("abi", abi_match),
        ("host_mode", host_mode_match),
        ("adapter_revision", adapter_revision_match),
        ("instance_binding", instance_binding_match),
    ] {
        if value != Some(true) {
            missing.push(name);
        }
    }
    let detail = if missing.is_empty() {
        "all provenance dimensions match".to_owned()
    } else {
        format!("provenance mismatch/unavailable: {}", missing.join(","))
    };
    ProvenanceOutcome {
        query_status: "answered",
        descriptor_match,
        artifact_match,
        abi_match,
        host_mode_match,
        adapter_revision_match,
        instance_binding_match,
        detail,
    }
}

fn query_instance_provenance(
    host: &mut PluginHost,
    handle: PluginHandle,
) -> ruviform_plugin_core::PluginProvenance {
    match host.execute(HostCommand::QueryProvenance { handle }) {
        Ok(HostReply::Provenance { provenance }) => *provenance,
        other => panic!("production provenance query failed: {other:?}"),
    }
}

fn make_scope(
    cfg: &AttachConfig,
    descriptor: PluginDescriptor,
    artifact_sha256: &str,
    initial_digest: &str,
    chunk: u32,
    program: CaseProgram,
    capture: OfflineRenderCaptureScope,
) -> OfflineRenderScope {
    OfflineRenderScope {
        plugin_id: descriptor.id.to_owned(),
        plugin_version: descriptor.version.to_owned(),
        artifact: OfflinePluginArtifact::BinarySha256(artifact_sha256.to_owned()),
        abi: offline_abi(),
        host_mode: OfflineHostMode::L1,
        adapter_revision: adapter_revision().to_owned(),
        buses: cfg.buses.clone(),
        port_format: cfg.port_format,
        bounds: cfg.bounds,
        process_config: cfg.process_config,
        frame_base: cfg.frame_base,
        policy: cfg.policy,
        budget: cfg.budget,
        live_input: false,
        latency_frames: L1_LATENCY,
        capture,
        initial_state_sha256: initial_digest.to_owned(),
        transport_program_sha256: transport_digest(chunk, program),
        tail: TailSpec::Known(TAIL_FRAMES),
    }
}

fn evidence_ref(artifact: &str, capture: OfflineRenderCaptureEvidence) -> OfflineRenderEvidenceRef {
    OfflineRenderEvidenceRef {
        artifact: artifact.to_owned(),
        oracle: ORACLE_NAME.to_owned(),
        capture,
    }
}

fn positive_capture_scope() -> OfflineRenderCaptureScope {
    OfflineRenderCaptureScope {
        capability: StateCaptureAgreementCapability::Declared,
        mode: OfflineCaptureMode::Agreed,
        provenance: OfflineCaptureProvenance::VerifiedAgreement,
        lifecycle_boundary: LifecycleState::Activated,
        initial_state_source: OfflineInitialStateSource::CoordinatedCapture,
    }
}

fn unsupported_capture_scope() -> OfflineRenderCaptureScope {
    OfflineRenderCaptureScope {
        capability: StateCaptureAgreementCapability::Unsupported,
        mode: OfflineCaptureMode::NoCapture,
        provenance: OfflineCaptureProvenance::NoCapture,
        lifecycle_boundary: LifecycleState::Activated,
        initial_state_source: OfflineInitialStateSource::ByteOnlySave,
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

fn positive_capture_evidence(byte_identical: bool) -> OfflineRenderCaptureEvidence {
    capture_evidence(
        OfflineCaptureTokenOutcome::ExactEchoConsumed,
        Some(byte_identical),
    )
}

fn unsupported_capture_evidence() -> OfflineRenderCaptureEvidence {
    capture_evidence(OfflineCaptureTokenOutcome::Unsupported, None)
}

struct InitialStateObservation {
    bytes: Vec<u8>,
    capture_scope: OfflineRenderCaptureScope,
    capture_evidence: OfflineRenderCaptureEvidence,
}

fn save_state_blob(host: &mut PluginHost, handle: PluginHandle) -> Vec<u8> {
    match host.execute(HostCommand::SaveState { handle }).unwrap() {
        HostReply::State { bytes } => bytes,
        other => panic!("unexpected save-state reply: {other:?}"),
    }
}

/// Captures canonical initial state at the stable Activated boundary before
/// processing. Coordinated positive cases require the rf#1072 Agreed seam;
/// fault-only negative scaffold cases honestly record capability Unsupported
/// and keep byte-only `SaveState` out of positive evidence.
fn capture_initial_state(
    host: &mut PluginHost,
    handle: PluginHandle,
    coordinated: bool,
) -> InitialStateObservation {
    let save_oracle = save_state_blob(host, handle);
    if coordinated {
        let context = match host.execute(HostCommand::BeginStateCapture { handle }) {
            Ok(HostReply::StateCaptureAgreement { context }) => context,
            other => panic!("unexpected begin capture reply: {other:?}"),
        };
        assert_eq!(context.boundary(), LifecycleState::Activated);
        let token = context.token();
        let outcome = match host.execute(HostCommand::CaptureState {
            handle,
            mode: StateCaptureMode::Agreed { token },
        }) {
            Ok(HostReply::CapturedState { outcome }) => outcome,
            other => panic!("unexpected capture reply: {other:?}"),
        };
        assert!(
            matches!(
                outcome.provenance,
                StateCaptureProvenance::VerifiedAgreement {
                    token: echoed,
                    lifecycle: LifecycleState::Activated,
                } if echoed == token
            ),
            "initial state capture must be VerifiedAgreement at Activated: {:?}",
            outcome.provenance
        );
        let byte_identical = outcome.bytes == save_oracle;
        assert!(
            byte_identical,
            "coordinated capture bytes must equal the same-state SaveState byte oracle"
        );
        InitialStateObservation {
            bytes: outcome.bytes,
            capture_scope: positive_capture_scope(),
            capture_evidence: positive_capture_evidence(byte_identical),
        }
    } else {
        assert_eq!(
            host.execute(HostCommand::BeginStateCapture { handle }),
            Err(HostError::Unsupported),
            "fault fixture has no coordinated capture seam; unsupported must stay explicit"
        );
        InitialStateObservation {
            bytes: save_oracle,
            capture_scope: unsupported_capture_scope(),
            capture_evidence: unsupported_capture_evidence(),
        }
    }
}

fn install_event_program(
    control: &mut ruviform_audio_plugin_bridge::PluginNodeControl,
    plan: Arc<TransportPlan<EventKind>>,
) {
    control.install_plan(plan, 0).expect("install event plan");
    control
        .request(TransportCommand::Play, NODE_CONTROL_PLAY_FRAME)
        .expect("play command");
}

fn oracle_planes() -> Vec<Vec<f32>> {
    let job_len = usize::try_from(JOB_END).unwrap();
    let emitted = usize::try_from(TOTAL_EMITTED).unwrap();
    let mut out = vec![Vec::with_capacity(emitted), Vec::with_capacity(emitted)];
    for (ch, plane) in out.iter_mut().enumerate() {
        let mut gain = 1.0_f64;
        let mut next_event = 0_usize;
        let events = gain_events();
        let mut processed = Vec::with_capacity(job_len);
        for pos in 0..job_len {
            while next_event < events.len()
                && events[next_event].frame <= u64::try_from(pos).unwrap()
            {
                gain = events[next_event].normalized * 2.0;
                next_event += 1;
            }
            #[expect(clippy::cast_possible_truncation)]
            let gain_f32 = gain as f32;
            processed.push(input_sample(ch, pos) * gain_f32);
        }
        let start = usize::try_from(RANGE_START).unwrap();
        plane.extend_from_slice(&processed[start..start + emitted]);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutcomeStatus {
    Pass,
    Fail,
    NotRun,
    Unsupported,
}

impl OutcomeStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "Pass",
            Self::Fail => "Fail",
            Self::NotRun => "NotRun",
            Self::Unsupported => "Unsupported",
        }
    }
}

#[derive(Clone)]
struct ArtifactOutcome {
    present: bool,
    sha256: Option<String>,
    path: String,
    detail: String,
}

fn validate_required_artifact(path: &Path, role: &str) -> ArtifactOutcome {
    let rendered_path = path.display().to_string();
    if !path.is_file() {
        return ArtifactOutcome {
            present: false,
            sha256: None,
            path: rendered_path,
            detail: format!("required {role} artifact missing at {}", path.display()),
        };
    }
    match std::fs::read(path) {
        Ok(bytes) => ArtifactOutcome {
            present: true,
            sha256: Some(sha256_hex(&bytes)),
            path: rendered_path,
            detail: format!("required {role} artifact present and readable"),
        },
        Err(error) => ArtifactOutcome {
            present: false,
            sha256: None,
            path: rendered_path,
            detail: format!(
                "required {role} artifact unreadable at {}: {error}",
                path.display()
            ),
        },
    }
}

fn generated_output_artifact(path: &Path) -> ArtifactOutcome {
    let rendered_path = path.display().to_string();
    if !path.is_file() {
        return ArtifactOutcome {
            present: false,
            sha256: None,
            path: rendered_path,
            detail: "generated output artifact absent after render".to_owned(),
        };
    }
    match std::fs::read(path) {
        Ok(bytes) => ArtifactOutcome {
            present: true,
            sha256: Some(sha256_hex(&bytes)),
            path: rendered_path,
            detail: "generated output artifact present after render".to_owned(),
        },
        Err(error) => ArtifactOutcome {
            present: false,
            sha256: None,
            path: rendered_path,
            detail: format!("generated output artifact unreadable after render: {error}"),
        },
    }
}

fn absent_artifact(detail: &str) -> ArtifactOutcome {
    ArtifactOutcome {
        present: false,
        sha256: None,
        path: String::new(),
        detail: detail.to_owned(),
    }
}

fn evidence_artifact() -> ArtifactOutcome {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("ci/fixtures/offline/offline-outcome.json");
    let present = path.is_file();
    let sha256 = if present {
        std::fs::read(&path).ok().map(|bytes| sha256_hex(&bytes))
    } else {
        None
    };
    ArtifactOutcome {
        present,
        sha256,
        path: path.display().to_string(),
        detail: "reference aggregate fixture, not a verdict for this invocation".to_owned(),
    }
}

#[derive(Default)]
struct CrashTimeoutObservation {
    lifecycle_state: Option<String>,
    failure_cause: Option<FailureCause>,
    exit_code: Option<i32>,
    exit_signal: Option<i32>,
    command_timeout_ms: Option<u64>,
    control_probe: Option<Result<HostReply, HostError>>,
}

impl CrashTimeoutObservation {
    fn probe_detail(&self) -> Option<String> {
        self.control_probe
            .as_ref()
            .map(|probe| format!("SaveState control probe after render: {probe:?}"))
    }
}

struct ProvenanceOutcome {
    query_status: &'static str,
    descriptor_match: Option<bool>,
    artifact_match: Option<bool>,
    abi_match: Option<bool>,
    host_mode_match: Option<bool>,
    adapter_revision_match: Option<bool>,
    instance_binding_match: Option<bool>,
    detail: String,
}

struct PhaseOutcome {
    case: &'static str,
    phase: &'static str,
    chunk: u32,
    plugin_id: String,
    plugin_name: &'static str,
    injection: &'static str,
    status: OutcomeStatus,
    failure_kind: Option<&'static str>,
    detail: String,
    oracle_name: String,
    oracle_bit_exact: Option<bool>,
    oracle_verdict: &'static str,
    verified_issued: bool,
    preflight_rejected: Option<bool>,
    frames_emitted: Option<u64>,
    passthrough_submits: Option<u64>,
    dropped_submits: Option<u64>,
    results_failed_observed: Option<u64>,
    results_dropped: Option<u64>,
    latency_frames: Option<u32>,
    capture_scope: Option<OfflineRenderCaptureScope>,
    capture_evidence: Option<OfflineRenderCaptureEvidence>,
    provenance: Option<ProvenanceOutcome>,
    post_start_save_state_byte_identical: Option<bool>,
    judgment: &'static str,
    initial_state_sha256: Option<String>,
    transport_program_sha256: Option<String>,
    runtime_transport_program_sha256: Option<String>,
    transport_program_digest_match: Option<bool>,
    fixture_artifact: ArtifactOutcome,
    runner_artifact: ArtifactOutcome,
    generated_output_artifact: ArtifactOutcome,
    crash_timeout: CrashTimeoutObservation,
}

fn outcome_shell(
    case: &'static str,
    phase: &'static str,
    chunk: u32,
    descriptor: PluginDescriptor,
    injection: &'static str,
) -> PhaseOutcome {
    PhaseOutcome {
        case,
        phase,
        chunk,
        plugin_id: descriptor.id.to_owned(),
        plugin_name: descriptor.name,
        injection,
        status: OutcomeStatus::NotRun,
        failure_kind: None,
        detail: "case not run".to_owned(),
        oracle_name: ORACLE_NAME.to_owned(),
        oracle_bit_exact: None,
        oracle_verdict: "not_run",
        verified_issued: false,
        preflight_rejected: None,
        frames_emitted: None,
        passthrough_submits: None,
        dropped_submits: None,
        results_failed_observed: None,
        results_dropped: None,
        latency_frames: None,
        capture_scope: None,
        capture_evidence: None,
        provenance: None,
        post_start_save_state_byte_identical: None,
        judgment: "negative",
        initial_state_sha256: None,
        transport_program_sha256: None,
        runtime_transport_program_sha256: None,
        transport_program_digest_match: None,
        fixture_artifact: validate_required_artifact(&fixture_path(), "input fixture cdylib"),
        runner_artifact: validate_required_artifact(&runner_path(), "L1 runner executable"),
        generated_output_artifact: absent_artifact("render not executed"),
        crash_timeout: CrashTimeoutObservation::default(),
    }
}

fn artifact_failure_outcome(mut outcome: PhaseOutcome) -> PhaseOutcome {
    let mut details = Vec::new();
    if !outcome.fixture_artifact.present {
        details.push(outcome.fixture_artifact.detail.clone());
    }
    if !outcome.runner_artifact.present {
        details.push(outcome.runner_artifact.detail.clone());
    }
    outcome.status = OutcomeStatus::Fail;
    outcome.failure_kind = Some("missing_required_input_artifact");
    outcome.detail = format!(
        "required artifact validation failed before spawn: {}",
        details.join("; ")
    );
    outcome.oracle_verdict = "not_run";
    outcome.generated_output_artifact =
        absent_artifact("render not executed because an input artifact was missing");
    outcome
}

#[derive(Clone, Copy)]
struct RenderCase {
    case: &'static str,
    phase: &'static str,
    chunk: u32,
    attestation_evidence: &'static str,
    final_verified_input: bool,
    judgment: &'static str,
    descriptor: PluginDescriptor,
    program: CaseProgram,
    mismatched_attestation_digest: bool,
}

fn wait_instance_failure(
    host: &mut PluginHost,
    handle: PluginHandle,
) -> Option<(ChildExit, FailureCause)> {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(notification) = host.try_recv_notification() {
            match notification {
                HostNotification::InstanceFailed {
                    handle: notified,
                    exit,
                    cause,
                    ..
                } if notified == handle => return Some((exit, cause)),
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    None
}

fn observe_fault_injection(
    host: &mut PluginHost,
    handle: PluginHandle,
    fault: FaultInjection,
) -> CrashTimeoutObservation {
    let mut observation = CrashTimeoutObservation::default();
    if matches!(fault, FaultInjection::Hang) {
        observation.command_timeout_ms =
            Some(u64::try_from(HANG_COMMAND_TIMEOUT.as_millis()).expect("timeout fits in u64"));
        observation.control_probe = Some(host.execute(HostCommand::SaveState { handle }));
    }
    if let Some((exit, cause)) = wait_instance_failure(host, handle) {
        observation.exit_code = exit.code;
        observation.exit_signal = exit.signal;
        observation.failure_cause = Some(cause);
    }
    observation.lifecycle_state = host
        .lifecycle_state(handle)
        .map(|state| format!("{state:?}"));
    observation
}

fn observation_matches(fault: FaultInjection, observation: &CrashTimeoutObservation) -> bool {
    match fault {
        FaultInjection::Abort => {
            observation.failure_cause.is_some()
                && (observation.exit_code.is_some() || observation.exit_signal.is_some())
        }
        FaultInjection::Exit { code } => {
            observation.failure_cause.is_some()
                && observation.exit_code == Some(i32::try_from(code).unwrap_or(i32::MAX))
        }
        FaultInjection::Hang => {
            observation.failure_cause == Some(FailureCause::Timeout)
                && matches!(
                    observation.control_probe,
                    Some(Err(HostError::CommandTimeout))
                )
        }
    }
}

fn observation_summary(observation: &CrashTimeoutObservation) -> String {
    format!(
        "lifecycle={:?}, failure_cause={:?}, exit_code={:?}, exit_signal={:?}, control_probe={:?}",
        observation.lifecycle_state,
        observation.failure_cause,
        observation.exit_code,
        observation.exit_signal,
        observation.probe_detail()
    )
}

fn cleanup_instance(host: &mut PluginHost, handle: PluginHandle) -> String {
    let initial = host.lifecycle_state(handle);
    let mut steps = Vec::new();
    if initial == Some(LifecycleState::Processing) {
        steps.push(format!(
            "StopProcessing={:?}",
            host.execute(HostCommand::StopProcessing { handle })
        ));
    }
    if matches!(
        initial,
        Some(LifecycleState::Processing | LifecycleState::Activated)
    ) {
        steps.push(format!(
            "Deactivate={:?}",
            host.execute(HostCommand::Deactivate { handle })
        ));
    }
    if initial.is_some() {
        steps.push(format!(
            "Destroy={:?}",
            host.execute(HostCommand::Destroy { handle })
        ));
    }
    if steps.is_empty() {
        "no live instance to destroy".to_owned()
    } else {
        steps.join("; ")
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one linear production lifecycle: artifact validation, host setup, attach, graph compile, render, oracle/fault observation, cleanup"
)]
fn run_render_case(case: RenderCase) -> PhaseOutcome {
    let mut outcome = outcome_shell(
        case.case,
        case.phase,
        case.chunk,
        case.descriptor,
        case.program.injection_label(),
    );
    outcome.judgment = case.judgment;
    outcome.latency_frames = Some(L1_LATENCY);
    if !outcome.fixture_artifact.present || !outcome.runner_artifact.present {
        return artifact_failure_outcome(outcome);
    }
    let artifact_sha256 = outcome
        .fixture_artifact
        .sha256
        .clone()
        .expect("present fixture artifact carries a hash");

    let mut host = PluginHost::new();
    let mut out_of_process = OutOfProcessSpec::new(case.descriptor, runner_program());
    out_of_process.lookahead_blocks = LOOKAHEAD_BLOCKS;
    if let Some(fault) = case.program.fault() {
        out_of_process.isolation = OutOfProcessIsolation::Dedicated;
        if matches!(fault, FaultInjection::Hang) {
            out_of_process.command_timeout = HANG_COMMAND_TIMEOUT;
        }
    }
    host.register_out_of_process(out_of_process).unwrap();
    let handle = instantiate(&mut host, case.descriptor.id);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    let initial =
        capture_initial_state(&mut host, handle, matches!(case.program, CaseProgram::Gain));
    if matches!(case.program, CaseProgram::Gain) {
        assert_eq!(component_gain(&initial.bytes), 1.0);
    }
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    assert_eq!(host.latency_frames(handle), Some(L1_LATENCY));
    let post_start_blob = save_state_blob(&mut host, handle);
    outcome.post_start_save_state_byte_identical = Some(post_start_blob == initial.bytes);

    let initial_digest = initial_state_digest(&initial.bytes);
    let instance_provenance = query_instance_provenance(&mut host, handle);
    let instance_token = instance_provenance
        .instance
        .value()
        .expect("production provenance query binds the instance")
        .token
        .clone();
    let cfg = attach_config();
    outcome.capture_scope = Some(initial.capture_scope.clone());
    outcome.capture_evidence = Some(initial.capture_evidence.clone());
    let mut scope = make_scope(
        &cfg,
        case.descriptor,
        &artifact_sha256,
        &initial_digest,
        case.chunk,
        case.program,
        initial.capture_scope.clone(),
    );
    outcome.provenance = Some(assess_provenance(
        &scope,
        Some(&instance_token),
        &instance_provenance,
    ));
    if case.mismatched_attestation_digest {
        scope.transport_program_sha256 = mismatched_transport_digest(case.chunk, case.program);
    }
    let transport_digest_value = scope.transport_program_sha256.clone();
    let evidence = evidence_ref(case.attestation_evidence, initial.capture_evidence.clone());
    let attestation = if matches!(case.program, CaseProgram::Gain) {
        OfflineRenderAttestation::verified(scope, evidence)
            .expect("scope is well-formed")
            .bind_instance(instance_token)
    } else {
        OfflineRenderAttestation::verified_negative_scaffold_unchecked(scope, evidence)
            .expect("negative fault scaffold scope is well-formed")
            .bind_instance(instance_token)
    };
    let attached = attach_with_offline_attestation(&mut host, handle, &cfg, &attestation)
        .expect("attach with scoped attestation");
    let mut control = attached.control;
    let runtime_event_plan = event_plan(case.program);
    install_event_program(&mut control, Arc::clone(&runtime_event_plan));

    let mut builder = GraphBuilder::new();
    let (source, source_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output, PortFormat::Audio(fmt()))],
    });
    let (processor, processor_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: attached.ports.clone(),
    });
    let (sink, sink_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input, PortFormat::Audio(fmt()))],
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
    let compiler_config = CompilerConfig {
        max_frames: FRAMES,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 16,
        max_channels: 4,
        max_delay_lines: 4,
        max_delay_frames: L1_LATENCY,
        max_processors: 4,
    };
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let mut prepared = PreparedRender::compile(&graph, &mut factory, compiler_config, 8, 64)
        .expect("compile prepared render");
    assert_eq!(prepared.total_latency(), u64::from(L1_LATENCY));
    assert_eq!(
        prepared.capabilities().get(&processor),
        Some(&OfflineRenderSupport::Verified)
    );
    let preflight_validation = prepared.validate_offline_capabilities();

    let mut transport = build_render_transport();
    let render_program_spec = RenderProgramSpec::new(case.chunk);
    let spec = render_program_spec.render_spec(sink_ports[0]);
    let mut feeder = SignalFeeder::new(INPUT_PROGRAM);
    let runtime_transport_digest = transport_program_digest(
        RenderProgramSpec::from_render_spec(&spec),
        &transport.commands,
        &runtime_event_plan,
        feeder.program,
    );
    outcome
        .runtime_transport_program_sha256
        .clone_from(&runtime_transport_digest);
    let digest_matches = runtime_transport_digest
        .as_deref()
        .is_some_and(|digest| attestation.runtime_transport_program_matches(digest));
    outcome.transport_program_digest_match = Some(digest_matches);
    if !digest_matches {
        outcome.status = OutcomeStatus::Fail;
        outcome.failure_kind = Some("render_program_digest_mismatch");
        outcome.preflight_rejected = Some(preflight_validation.is_err());
        outcome.oracle_verdict = "not_run_digest_mismatch";
        outcome.generated_output_artifact = absent_artifact(
            "render not executed because the runtime render program digest mismatches the attestation scope",
        );
        let cleanup = cleanup_instance(&mut host, handle);
        outcome.detail = format!(
            "attestation transport_program_sha256={} does not match runtime digest {:?}; offline preflight_rejected={} because the digest is not attach-observable, so the runtime gate stopped before render; cleanup: {cleanup}",
            attestation.scope().transport_program_sha256,
            outcome.runtime_transport_program_sha256,
            preflight_validation.is_err()
        );
        return outcome;
    }
    preflight_validation.unwrap();

    let (_scratch, dest) = Scratch::new(case.case);
    let captured = Arc::new(Mutex::new(Captured::default()));
    let render_result = render(
        &mut prepared,
        &mut transport,
        &spec,
        &mut feeder,
        capture_output(&dest, Arc::clone(&captured)),
        &Progress::new(),
        &CancellationToken::new(),
        &mut no_events,
    );
    drop(prepared);

    let generated_output = generated_output_artifact(&dest);
    let counters = host.audio_counters(handle);
    let mut positive_status = OutcomeStatus::Fail;
    let mut positive_failure_kind = Some("render_error");
    let render_detail: String;
    let mut frames_emitted = None;
    let mut oracle_bit_exact = None;
    let mut oracle_verdict = "not_run";
    match render_result {
        Err(error) => {
            render_detail = format!("render error: {error}");
        }
        Ok(receipt) => {
            frames_emitted = Some(receipt.frames_emitted);
            match case.program {
                CaseProgram::Gain => {
                    let got = captured.lock().unwrap();
                    let expected = oracle_planes();
                    let exact = got.planes.len() == 2
                        && got.planes.iter().zip(expected.iter()).all(|(a, e)| {
                            a.len() == e.len()
                                && a.iter().zip(e).all(|(x, y)| x.to_bits() == y.to_bits())
                        });
                    oracle_bit_exact = Some(exact);
                    oracle_verdict = if exact {
                        "bit_exact_match"
                    } else {
                        "bit_exact_mismatch"
                    };
                    if !exact {
                        let mut first_mismatch = None;
                        if got.planes.len() == 2 {
                            'outer: for (ch, expected_plane) in expected.iter().enumerate() {
                                for (i, (a, e)) in
                                    got.planes[ch].iter().zip(expected_plane).enumerate()
                                {
                                    if a.to_bits() != e.to_bits() {
                                        first_mismatch = Some((ch, i, *a, *e));
                                        break 'outer;
                                    }
                                }
                            }
                        }
                        render_detail = format!("oracle mismatch: {first_mismatch:?}");
                        positive_failure_kind = Some("oracle_mismatch");
                    } else if receipt.frames_emitted != TOTAL_EMITTED {
                        render_detail = format!(
                            "emitted frame count {} != {TOTAL_EMITTED}",
                            receipt.frames_emitted
                        );
                        positive_failure_kind = Some("emitted_frame_count_mismatch");
                    } else if counters.is_some_and(|c| {
                        c.dropped_submits != 0
                            || c.results_failed_observed != 0
                            || c.results_dropped != 0
                            || c.passthrough_submits != u64::from(LOOKAHEAD_BLOCKS)
                    }) {
                        render_detail = format!("L1 counter anomaly: {counters:?}");
                        positive_failure_kind = Some("l1_counter_anomaly");
                    } else {
                        positive_status = OutcomeStatus::Pass;
                        positive_failure_kind = None;
                        render_detail = "bit-exact oracle match with matched L1 blocks".to_owned();
                    }
                }
                CaseProgram::Fault(_) => {
                    oracle_verdict = "not_applicable_crash_timeout";
                    render_detail = format!(
                        "render completed with {} emitted frames; independent PCM oracle comparison is not applicable because the injected crash/timeout prevents a complete independent plugin output",
                        receipt.frames_emitted
                    );
                }
            }
        }
    }

    outcome.generated_output_artifact = generated_output;
    outcome.frames_emitted = frames_emitted;
    outcome.passthrough_submits = counters.map(|c| c.passthrough_submits);
    outcome.dropped_submits = counters.map(|c| c.dropped_submits);
    outcome.results_failed_observed = counters.map(|c| c.results_failed_observed);
    outcome.results_dropped = counters.map(|c| c.results_dropped);
    outcome.latency_frames = Some(L1_LATENCY);
    outcome.initial_state_sha256 = Some(initial_digest);
    outcome.transport_program_sha256 = Some(transport_digest_value);
    outcome.oracle_bit_exact = oracle_bit_exact;
    outcome.oracle_verdict = oracle_verdict;

    if let Some(fault) = case.program.fault() {
        "not-applicable-crash-timeout-oracle".clone_into(&mut outcome.oracle_name);
        let observation = observe_fault_injection(&mut host, handle, fault);
        let matched = observation_matches(fault, &observation);
        let summary = observation_summary(&observation);
        outcome.crash_timeout = observation;
        outcome.status = OutcomeStatus::Fail;
        if matched {
            outcome.failure_kind = Some(fault.failure_kind());
            outcome.detail = format!(
                "injected {} fired from the fault event at frame 1 of the first rendered process block; authoritative host observation: {summary}; render detail: {render_detail}",
                fault.label()
            );
        } else {
            outcome.failure_kind = Some("injection_delivery_failure");
            outcome.detail = format!(
                "injected {} was programmed at frame 1 of the first rendered process block, but the expected authoritative host observation was absent: {summary}; render detail: {render_detail}",
                fault.label()
            );
        }
    } else {
        outcome.status = positive_status;
        outcome.failure_kind = positive_failure_kind;
        outcome.detail = render_detail;
    }
    outcome.verified_issued = case.final_verified_input && outcome.status == OutcomeStatus::Pass;
    let cleanup = cleanup_instance(&mut host, handle);
    outcome.detail.push_str("; cleanup: ");
    outcome.detail.push_str(&cleanup);
    outcome
}

#[expect(
    clippy::too_many_lines,
    reason = "the negative preflight case is one linear production lifecycle: host setup, mismatched attach, graph compile, validation, cleanup"
)]
fn run_scope_mismatch_case() -> PhaseOutcome {
    let mut outcome = outcome_shell(
        "attestation_live_input_scope_mismatch",
        "negative_preflight",
        FRAMES_U32,
        expected_descriptor(),
        "attestation_scope_mismatch",
    );
    if !outcome.fixture_artifact.present || !outcome.runner_artifact.present {
        return artifact_failure_outcome(outcome);
    }
    let artifact_sha256 = outcome
        .fixture_artifact
        .sha256
        .clone()
        .expect("present fixture artifact carries a hash");
    let mut host = PluginHost::new();
    let mut out_of_process = OutOfProcessSpec::new(expected_descriptor(), runner_program());
    out_of_process.lookahead_blocks = LOOKAHEAD_BLOCKS;
    host.register_out_of_process(out_of_process).unwrap();
    let handle = instantiate(&mut host, expected_descriptor().id);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    let initial = capture_initial_state(&mut host, handle, true);
    assert_eq!(component_gain(&initial.bytes), 1.0);
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    let instance_token = query_instance_provenance(&mut host, handle)
        .instance
        .value()
        .expect("scope mismatch instance has a host binding")
        .token
        .clone();
    let initial_digest = initial_state_digest(&initial.bytes);
    let cfg = attach_config();
    outcome.capture_scope = Some(initial.capture_scope.clone());
    outcome.capture_evidence = Some(initial.capture_evidence.clone());
    let mut scope = make_scope(
        &cfg,
        expected_descriptor(),
        &artifact_sha256,
        &initial_digest,
        FRAMES_U32,
        CaseProgram::Gain,
        initial.capture_scope.clone(),
    );
    scope.live_input = true;
    let transport_digest_value = scope.transport_program_sha256.clone();
    let attestation = OfflineRenderAttestation::verified(
        scope,
        evidence_ref(
            "ci/fixtures/offline/offline-outcome.json#vst3-scope-mismatch",
            initial.capture_evidence.clone(),
        ),
    )
    .expect("scope is well-formed")
    .bind_instance(instance_token);
    let attached = attach_with_offline_attestation(&mut host, handle, &cfg, &attestation)
        .expect("attach with mismatched scope still exercises the production seam");

    let mut builder = GraphBuilder::new();
    let (source, source_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output, PortFormat::Audio(fmt()))],
    });
    let (processor, processor_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: attached.ports.clone(),
    });
    let (sink, sink_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input, PortFormat::Audio(fmt()))],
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
    let compiler_config = CompilerConfig {
        max_frames: FRAMES,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 16,
        max_channels: 4,
        max_delay_lines: 4,
        max_delay_frames: L1_LATENCY,
        max_processors: 4,
    };
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let prepared = PreparedRender::compile(&graph, &mut factory, compiler_config, 8, 64)
        .expect("compile prepared render");
    let support = prepared.capabilities().get(&processor).copied();
    let validation = prepared.validate_offline_capabilities();
    let rejected = validation.is_err();
    drop(prepared);
    let cleanup = cleanup_instance(&mut host, handle);

    outcome.status = OutcomeStatus::Fail;
    outcome.failure_kind = Some("attestation_scope_mismatch");
    outcome.detail = format!(
        "attestation live_input=true mismatches attach live_input=false; projected support={support:?}; validation={validation:?}; preflight_rejected={rejected}; cleanup: {cleanup}"
    );
    outcome.oracle_verdict = "not_applicable_scope_mismatch";
    outcome.preflight_rejected = Some(rejected);
    outcome.latency_frames = Some(L1_LATENCY);
    outcome.initial_state_sha256 = Some(initial_digest);
    outcome.transport_program_sha256 = Some(transport_digest_value);
    outcome.generated_output_artifact = absent_artifact(
        "render not executed because offline preflight rejects the mismatched attestation",
    );
    outcome
}

#[expect(
    clippy::too_many_lines,
    reason = "the capture provenance negative matrix is one linear production lifecycle plus constructor/projection assertions serialized in the deterministic lane"
)]
fn run_capture_provenance_negative_case() -> PhaseOutcome {
    let mut outcome = outcome_shell(
        "capture_provenance_negative_matrix",
        "negative_capture_provenance",
        FRAMES_U32,
        expected_fault_descriptor(),
        "capture_provenance_negative",
    );
    if !outcome.fixture_artifact.present || !outcome.runner_artifact.present {
        return artifact_failure_outcome(outcome);
    }
    let artifact_sha256 = outcome
        .fixture_artifact
        .sha256
        .clone()
        .expect("present fixture artifact carries a hash");
    let mut host = PluginHost::new();
    let mut out_of_process = OutOfProcessSpec::new(expected_fault_descriptor(), runner_program());
    out_of_process.lookahead_blocks = LOOKAHEAD_BLOCKS;
    host.register_out_of_process(out_of_process).unwrap();
    let handle = instantiate(&mut host, expected_fault_descriptor().id);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();

    let begin = host.execute(HostCommand::BeginStateCapture { handle });
    let initial_blob = save_state_blob(&mut host, handle);
    let initial_digest = initial_state_digest(&initial_blob);
    let cfg = attach_config();
    let mut unsupported_scope = make_scope(
        &cfg,
        expected_fault_descriptor(),
        &artifact_sha256,
        &initial_digest,
        FRAMES_U32,
        CaseProgram::Gain,
        unsupported_capture_scope(),
    );
    let observed_capture_scope = unsupported_scope.capture.clone();
    let unsupported_evidence = evidence_ref(
        "ci/fixtures/offline/offline-outcome.json#capture-provenance-negative",
        unsupported_capture_evidence(),
    );
    let constructor_rejects_unsupported = matches!(
        OfflineRenderAttestation::verified(unsupported_scope.clone(), unsupported_evidence.clone(),),
        Err(
            ruviform_audio_plugin_bridge::OfflineRenderAttestationError::InvalidCaptureScope(
                "capability"
            )
        )
    );

    let mut byte_only_scope = unsupported_scope.clone();
    byte_only_scope.capture.initial_state_source = OfflineInitialStateSource::ByteOnlySave;
    let constructor_rejects_byte_only = matches!(
        OfflineRenderAttestation::verified(byte_only_scope, unsupported_evidence.clone()),
        Err(ruviform_audio_plugin_bridge::OfflineRenderAttestationError::InvalidCaptureScope(_))
    );

    unsupported_scope.capture = OfflineRenderCaptureScope {
        capability: StateCaptureAgreementCapability::Declared,
        mode: OfflineCaptureMode::AdHoc,
        provenance: OfflineCaptureProvenance::HostStableBoundary,
        lifecycle_boundary: LifecycleState::Activated,
        initial_state_source: OfflineInitialStateSource::AdHocCapture,
    };
    let constructor_rejects_host_stable = matches!(
        OfflineRenderAttestation::verified(unsupported_scope.clone(), unsupported_evidence.clone(),),
        Err(ruviform_audio_plugin_bridge::OfflineRenderAttestationError::InvalidCaptureScope(_))
    );

    let positive_scope = make_scope(
        &cfg,
        expected_fault_descriptor(),
        &artifact_sha256,
        &initial_digest,
        FRAMES_U32,
        CaseProgram::Gain,
        positive_capture_scope(),
    );
    let mut token_bad = positive_capture_evidence(true);
    token_bad.token_outcome = OfflineCaptureTokenOutcome::ReuseRejected;
    let constructor_rejects_token_reuse = matches!(
        OfflineRenderAttestation::verified(
            positive_scope,
            evidence_ref(
                "ci/fixtures/offline/offline-outcome.json#capture-token-negative",
                token_bad,
            ),
        ),
        Err(
            ruviform_audio_plugin_bridge::OfflineRenderAttestationError::InvalidCaptureEvidence(
                "token_outcome"
            )
        )
    );

    let unsupported_attestation = OfflineRenderAttestation::unsupported(
        unsupported_scope.clone(),
        "coordinated capture seam unsupported; byte-only save is not provenance",
    )
    .expect("unsupported attestation");
    let attached =
        attach_with_offline_attestation(&mut host, handle, &cfg, &unsupported_attestation)
            .expect("attach unsupported attestation");
    let unsupported_projection_is_unknown =
        attached.node.offline_support() == OfflineRenderSupport::Unknown;
    drop(attached);
    let cleanup = cleanup_instance(&mut host, handle);

    let pass = matches!(begin, Err(HostError::Unsupported))
        && constructor_rejects_unsupported
        && constructor_rejects_byte_only
        && constructor_rejects_host_stable
        && constructor_rejects_token_reuse
        && unsupported_projection_is_unknown;
    outcome.status = if pass {
        OutcomeStatus::Pass
    } else {
        OutcomeStatus::Fail
    };
    outcome.failure_kind = (!pass).then_some("capture_provenance_negative_matrix_failed");
    outcome.detail = format!(
        "begin={begin:?}; constructor unsupported/byte-only/host-stable/token-reuse rejections={constructor_rejects_unsupported}/{constructor_rejects_byte_only}/{constructor_rejects_host_stable}/{constructor_rejects_token_reuse}; unsupported projection Unknown={unsupported_projection_is_unknown}; byte-only SaveState remained oracle-only; cleanup: {cleanup}"
    );
    outcome.oracle_verdict = "not_applicable_capture_provenance_negative";
    outcome.latency_frames = Some(L1_LATENCY);
    outcome.capture_scope = Some(observed_capture_scope);
    outcome.capture_evidence = Some(unsupported_capture_evidence());
    outcome.initial_state_sha256 = Some(initial_digest.clone());
    outcome.transport_program_sha256 = Some(transport_digest(FRAMES_U32, CaseProgram::Gain));
    outcome.generated_output_artifact =
        absent_artifact("render not executed for capture provenance negative validation");
    outcome
}

#[expect(
    clippy::too_many_lines,
    reason = "one linear production lifecycle for the provenance mismatch negative regression"
)]
fn run_provenance_mismatch_case(instance_mismatch: bool) -> PhaseOutcome {
    let (case, failure_kind, evidence_tag) = if instance_mismatch {
        (
            "provenance_instance_mismatch",
            "provenance_instance_mismatch",
            "instance-mismatch",
        )
    } else {
        (
            "provenance_binary_mismatch",
            "provenance_binary_mismatch",
            "binary-mismatch",
        )
    };
    let mut outcome = outcome_shell(
        case,
        "negative_provenance",
        FRAMES_U32,
        expected_descriptor(),
        failure_kind,
    );
    if !outcome.fixture_artifact.present || !outcome.runner_artifact.present {
        return artifact_failure_outcome(outcome);
    }
    let artifact_sha256 = outcome
        .fixture_artifact
        .sha256
        .clone()
        .expect("present fixture artifact carries a hash");
    let mut host = PluginHost::new();
    let mut out_of_process = OutOfProcessSpec::new(expected_descriptor(), runner_program());
    out_of_process.lookahead_blocks = LOOKAHEAD_BLOCKS;
    host.register_out_of_process(out_of_process).unwrap();
    let measurement = instantiate(&mut host, expected_descriptor().id);
    let other = instantiate(&mut host, expected_descriptor().id);
    for handle in [measurement, other] {
        host.execute(HostCommand::Initialize { handle }).unwrap();
        host.execute(HostCommand::Activate {
            handle,
            config: config(),
        })
        .unwrap();
    }
    // The coordinated capture boundary is stable Activated. Capture before
    // either instance enters Processing; otherwise BeginStateCapture is the
    // defined InvalidValue rejection rather than provenance evidence.
    let initial = capture_initial_state(&mut host, measurement, true);
    for handle in [measurement, other] {
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
    }
    let initial_digest = initial_state_digest(&initial.bytes);
    let measurement_provenance = query_instance_provenance(&mut host, measurement);
    let measurement_token = measurement_provenance
        .instance
        .value()
        .expect("measurement instance has a host binding")
        .token
        .clone();
    let target = if instance_mismatch {
        other
    } else {
        measurement
    };
    let target_provenance = query_instance_provenance(&mut host, target);
    let cfg = attach_config();
    let mut scope = make_scope(
        &cfg,
        expected_descriptor(),
        &artifact_sha256,
        &initial_digest,
        FRAMES_U32,
        CaseProgram::Gain,
        initial.capture_scope.clone(),
    );
    if !instance_mismatch {
        let mutated = artifact_sha256.replacen(
            artifact_sha256.chars().next().expect("sha256 is non-empty"),
            if artifact_sha256.starts_with('0') {
                "1"
            } else {
                "0"
            },
            1,
        );
        scope.artifact = OfflinePluginArtifact::BinarySha256(mutated);
    }
    outcome.provenance = Some(assess_provenance(
        &scope,
        Some(&measurement_token),
        &target_provenance,
    ));
    let evidence_path = format!("ci/fixtures/offline/offline-outcome.json#{evidence_tag}");
    let attestation = OfflineRenderAttestation::verified(
        scope,
        evidence_ref(&evidence_path, initial.capture_evidence.clone()),
    )
    .expect("mismatch negative scope is well-formed")
    .bind_instance(measurement_token);
    let attached = attach_with_offline_attestation(&mut host, target, &cfg, &attestation)
        .expect("production attach path accepts the mismatched attestation input");
    let projected = attached.node.offline_support();
    drop(attached);
    let pass = projected == OfflineRenderSupport::Unknown;
    let cleanup_target = cleanup_instance(&mut host, target);
    let cleanup_measurement = if target == measurement {
        "same instance".to_owned()
    } else {
        cleanup_instance(&mut host, measurement)
    };
    outcome.status = OutcomeStatus::Fail;
    outcome.failure_kind = Some(if pass {
        failure_kind
    } else {
        "provenance_negative_regression_failed"
    });
    outcome.detail = format!(
        "intentional {failure_kind}: projected support={projected:?}, expected Unknown; provenance={}; cleanup target={cleanup_target}; measurement={cleanup_measurement}",
        outcome
            .provenance
            .as_ref()
            .map_or("missing".to_owned(), |p| p.detail.clone())
    );
    outcome.oracle_verdict = "not_applicable_provenance_mismatch";
    outcome.latency_frames = Some(L1_LATENCY);
    outcome.capture_scope = Some(initial.capture_scope.clone());
    outcome.capture_evidence = Some(initial.capture_evidence.clone());
    outcome.initial_state_sha256 = Some(initial_digest);
    outcome.transport_program_sha256 = Some(transport_digest(FRAMES_U32, CaseProgram::Gain));
    outcome.generated_output_artifact =
        absent_artifact("render not executed for provenance mismatch negative validation");
    outcome
}

fn run_missing_artifact_case() -> PhaseOutcome {
    let mut outcome = outcome_shell(
        "missing_required_fixture_validation",
        "validation_probe",
        FRAMES_U32,
        expected_descriptor(),
        "missing_artifact",
    );
    let (scratch, _dest) = Scratch::new("missing-artifact-probe");
    let missing_path = scratch.0.join("definitely-missing-fixture.bin");
    let probe = validate_required_artifact(&missing_path, "input fixture cdylib");
    outcome.fixture_artifact = probe;
    outcome.status = OutcomeStatus::Fail;
    outcome.failure_kind = Some("missing_required_input_artifact");
    outcome.detail = format!(
        "non-destructive validation probe through the same required-artifact boundary: {}",
        outcome.fixture_artifact.detail
    );
    outcome.oracle_verdict = "not_run";
    outcome.generated_output_artifact =
        absent_artifact("render not executed because the required input artifact is absent");
    outcome
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < ' ' => write!(out, "\\u{:04x}", ch as u32).unwrap(),
            ch => out.push(ch),
        }
    }
    out
}

fn opt_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn opt_i32(value: Option<i32>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn opt_bool(value: Option<bool>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn opt_str(value: Option<&str>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| format!("\"{}\"", json_escape(v)))
}

fn provenance_json(provenance: Option<&ProvenanceOutcome>) -> String {
    let Some(provenance) = provenance else {
        return "null".to_owned();
    };
    format!(
        "{{\"query_status\":\"{}\",\"descriptor_match\":{},\"artifact_match\":{},\"abi_match\":{},\"host_mode_match\":{},\"adapter_revision_match\":{},\"instance_binding_match\":{},\"detail\":\"{}\"}}",
        provenance.query_status,
        opt_bool(provenance.descriptor_match),
        opt_bool(provenance.artifact_match),
        opt_bool(provenance.abi_match),
        opt_bool(provenance.host_mode_match),
        opt_bool(provenance.adapter_revision_match),
        opt_bool(provenance.instance_binding_match),
        json_escape(&provenance.detail)
    )
}

fn artifact_json(artifact: &ArtifactOutcome) -> String {
    format!(
        "{{\"present\":{},\"sha256\":{},\"path\":\"{}\",\"detail\":\"{}\"}}",
        artifact.present,
        opt_str(artifact.sha256.as_deref()),
        json_escape(&artifact.path),
        json_escape(&artifact.detail)
    )
}

fn lifecycle_json_name(state: LifecycleState) -> &'static str {
    match state {
        LifecycleState::Created => "Created",
        LifecycleState::Initialized => "Initialized",
        LifecycleState::Activated => "Activated",
        LifecycleState::Processing => "Processing",
        LifecycleState::Failed => "Failed",
        LifecycleState::Destroyed => "Destroyed",
        _ => "Unknown",
    }
}

fn capture_json(outcome: &PhaseOutcome) -> String {
    let scope = outcome.capture_scope.as_ref();
    let evidence = outcome.capture_evidence.as_ref();
    let capability = scope.map_or("null", |scope| match scope.capability {
        StateCaptureAgreementCapability::Declared => "\"Declared\"",
        StateCaptureAgreementCapability::Unsupported => "\"Unsupported\"",
        _ => "\"Unknown\"",
    });
    let mode = scope.map_or_else(
        || "null".to_owned(),
        |scope| format!("\"{}\"", scope.mode.as_str()),
    );
    let provenance = scope.map_or_else(
        || "null".to_owned(),
        |scope| format!("\"{}\"", scope.provenance.as_str()),
    );
    let lifecycle = scope.map_or_else(
        || "null".to_owned(),
        |scope| format!("\"{}\"", lifecycle_json_name(scope.lifecycle_boundary)),
    );
    let source = scope.map_or_else(
        || "null".to_owned(),
        |scope| format!("\"{}\"", scope.initial_state_source.as_str()),
    );
    let token_result = evidence.map_or_else(
        || "null".to_owned(),
        |evidence| format!("\"{}\"", evidence.token_outcome.as_str()),
    );
    let oracle_identical = opt_bool(evidence.and_then(|e| e.save_state_oracle_byte_identical));
    let post_start = opt_bool(outcome.post_start_save_state_byte_identical);
    format!(
        "{{\"capability\":{capability},\"mode\":{mode},\"provenance\":{provenance},\"lifecycle_boundary\":{lifecycle},\"initial_state_source\":{source},\"agreement_token\":{{\"result\":{token_result},\"raw_token_recorded\":false,\"ephemeral\":true}},\"save_state_oracle_byte_identical\":{oracle_identical},\"post_start_save_state_byte_identical\":{post_start}}}"
    )
}

fn outcome_json(outcome: &PhaseOutcome) -> String {
    let schema = OUTCOME_SCHEMA;
    let abi = abi_name();
    let plugin_id = json_escape(&outcome.plugin_id);
    let plugin_name = json_escape(outcome.plugin_name);
    let case = json_escape(outcome.case);
    let phase = json_escape(outcome.phase);
    let injection = json_escape(outcome.injection);
    let chunk = outcome.chunk;
    let status = outcome.status.as_str();
    let failure_kind = opt_str(outcome.failure_kind);
    let detail = json_escape(&outcome.detail);
    let oracle_name = json_escape(&outcome.oracle_name);
    let oracle_bit_exact = opt_bool(outcome.oracle_bit_exact);
    let oracle_verdict = json_escape(outcome.oracle_verdict);
    let verified_issued = outcome.verified_issued;
    let preflight_rejected = opt_bool(outcome.preflight_rejected);
    let frames_emitted = opt_u64(outcome.frames_emitted);
    let latency_frames = opt_u64(outcome.latency_frames.map(u64::from));
    let initial_method = json_escape(
        "coordinated Agreed CaptureState at stable Activated boundary before StartProcessing for positive state; byte-only SaveState only as explicit unsupported negative scaffold",
    );
    let initial_state_sha256 = opt_str(outcome.initial_state_sha256.as_deref());
    let transport_program_sha256 = opt_str(outcome.transport_program_sha256.as_deref());
    let runtime_transport_program_sha256 =
        opt_str(outcome.runtime_transport_program_sha256.as_deref());
    let transport_program_digest_match = opt_bool(outcome.transport_program_digest_match);
    let fixture = artifact_json(&outcome.fixture_artifact);
    let runner = artifact_json(&outcome.runner_artifact);
    let generated = artifact_json(&outcome.generated_output_artifact);
    let evidence = artifact_json(&evidence_artifact());
    let adapter_revision = json_escape(adapter_revision());
    let passthrough = opt_u64(outcome.passthrough_submits);
    let dropped = opt_u64(outcome.dropped_submits);
    let results_failed = opt_u64(outcome.results_failed_observed);
    let results_dropped = opt_u64(outcome.results_dropped);
    let lifecycle_state = opt_str(outcome.crash_timeout.lifecycle_state.as_deref());
    let failure_cause = opt_str(
        outcome
            .crash_timeout
            .failure_cause
            .map(|cause| format!("{cause:?}"))
            .as_deref(),
    );
    let exit_code = opt_i32(outcome.crash_timeout.exit_code);
    let exit_signal = opt_i32(outcome.crash_timeout.exit_signal);
    let command_timeout_ms = opt_u64(outcome.crash_timeout.command_timeout_ms);
    let control_probe = opt_str(outcome.crash_timeout.probe_detail().as_deref());
    let capture = capture_json(outcome);
    let provenance = provenance_json(outcome.provenance.as_ref());
    let judgment = json_escape(outcome.judgment);
    let mut out = String::new();
    write!(
        out,
        "{{\"schema\":\"{schema}\",\"abi\":\"{abi}\",\"host_mode\":\"L1\",\"plugin\":{{\"id\":\"{plugin_id}\",\"name\":\"{plugin_name}\",\"version\":\"0.0.0\"}},\"case\":\"{case}\",\"phase\":\"{phase}\",\"injection\":\"{injection}\",\"callback_chunk\":{chunk},\"process_config\":{{\"sample_rate\":{RATE},\"min_frames\":1,\"max_frames\":{FRAMES_U32},\"channels\":2}},\"lookahead_blocks\":{LOOKAHEAD_BLOCKS},\"range\":{{\"start\":{RANGE_START},\"end\":{RANGE_END}}},\"live_input\":false,\"status\":\"{status}\",\"failure_kind\":{failure_kind},\"detail\":\"{detail}\",\"oracle\":{{\"name\":\"{oracle_name}\",\"bit_exact\":{oracle_bit_exact},\"verdict\":\"{oracle_verdict}\"}},\"verified_issued\":{verified_issued},\"preflight_rejected\":{preflight_rejected},\"frames_emitted\":{frames_emitted},\"latency_frames\":{latency_frames},\"tail_spec\":\"Known({TAIL_FRAMES})\",\"capture\":{capture},\"provenance\":{provenance},\"judgment\":\"{judgment}\",\"initial_state\":{{\"method\":\"{initial_method}\",\"sha256\":{initial_state_sha256}}},\"transport_program_sha256\":{transport_program_sha256},\"runtime_transport_program_sha256\":{runtime_transport_program_sha256},\"transport_program_digest_match\":{transport_program_digest_match},\"artifacts\":{{\"required_input_fixture\":{fixture},\"runner\":{runner},\"generated_output\":{generated},\"evidence\":{evidence}}},\"adapter_revision\":\"{adapter_revision}\",\"counters\":{{\"passthrough_submits\":{passthrough},\"dropped_submits\":{dropped},\"results_failed_observed\":{results_failed},\"results_dropped\":{results_dropped}}},\"crash_timeout\":{{\"lifecycle_state\":{lifecycle_state},\"failure_cause\":{failure_cause},\"exit_code\":{exit_code},\"exit_signal\":{exit_signal},\"command_timeout_ms\":{command_timeout_ms},\"control_probe\":{control_probe}}}}}"
    )
    .unwrap();
    out
}

fn emit_outcome(outcome: &PhaseOutcome) {
    let _ = writeln!(
        std::io::stderr(),
        "RF1071_OUTCOME_JSON={}",
        outcome_json(outcome)
    );
}

fn assert_negative_outcome(outcome: &PhaseOutcome, failure_kind: &'static str) {
    assert_eq!(
        outcome.status,
        OutcomeStatus::Fail,
        "{} must be recorded as Fail, not skipped or collapsed: {}",
        outcome.case,
        outcome.detail
    );
    assert_eq!(outcome.failure_kind, Some(failure_kind));
    assert!(
        !outcome.detail.is_empty(),
        "failure detail must be non-empty"
    );
    assert!(
        !outcome.verified_issued,
        "negative outcomes must never issue Verified"
    );
}

#[test]
#[ignore = "schema/classifier control for the rf1071 outcome vocabulary; runs in the canonical ignored L1 lane but spawns no plugin"]
fn outcome_vocabulary_negative_controls() {
    assert_eq!(OutcomeStatus::Pass.as_str(), "Pass");
    assert_eq!(OutcomeStatus::Fail.as_str(), "Fail");
    assert_eq!(OutcomeStatus::NotRun.as_str(), "NotRun");
    assert_eq!(OutcomeStatus::Unsupported.as_str(), "Unsupported");
    assert_ne!(
        OutcomeStatus::Unsupported.as_str(),
        OutcomeStatus::Fail.as_str()
    );
    assert_ne!(
        OutcomeStatus::Unsupported.as_str(),
        OutcomeStatus::NotRun.as_str()
    );

    let mut unsupported = outcome_shell(
        "schema_negative_control",
        "classifier_control",
        0,
        expected_descriptor(),
        "none",
    );
    unsupported.status = OutcomeStatus::Unsupported;
    unsupported.failure_kind = Some("technical_unsupported");
    unsupported.detail =
        "synthetic classifier control: Unsupported remains a distinct outcome".to_owned();
    let json = outcome_json(&unsupported);
    assert!(json.contains("\"status\":\"Unsupported\""));
    assert!(json.contains("\"failure_kind\":\"technical_unsupported\""));
    assert!(json.contains("\"detail\":\"synthetic classifier control"));
    assert!(json.contains("\"schema\":\"rf1071-offline-outcome/5\""));
    let reference = evidence_artifact();
    assert!(reference.present);
    assert_eq!(
        reference.sha256.as_deref(),
        Some("abc167da2fa6415bbd8ed9ac79f35b7acc10cdff266b231a94dde437e1ca0c73")
    );
    assert!(json.contains("\"capture\":{"));
    assert!(json.contains("\"provenance\":null"));
    assert!(json.contains("\"agreement_token\":{"));
    assert!(json.contains("\"raw_token_recorded\":false"));
    assert!(json.contains("\"judgment\":\"negative\""));
    assert!(json.contains("\"runtime_transport_program_sha256\":null"));
    assert!(json.contains("\"transport_program_digest_match\":null"));
}

#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and l1-runner — `mise run test-l1-real-plugin` builds both and selects this test"]
#[expect(
    clippy::too_many_lines,
    reason = "the harness intentionally serializes positive controls and the AC8 negative matrix in one deterministic lane"
)]
fn real_stateful_offline_render_verification_harness() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let canonical_transport = build_render_transport();
    let canonical_plan = event_plan(CaseProgram::Gain);
    let canonical_digest = transport_program_digest(
        RenderProgramSpec::new(FRAMES_U32),
        &canonical_transport.commands,
        &canonical_plan,
        INPUT_PROGRAM,
    );
    assert_eq!(
        canonical_digest,
        Some(transport_digest(FRAMES_U32, CaseProgram::Gain)),
        "the reference digest must be the same canonical serialization as the runtime gate"
    );
    let mut altered_input = INPUT_PROGRAM;
    altered_input.position_coefficient += 1;
    assert_ne!(
        canonical_digest,
        transport_program_digest(
            RenderProgramSpec::new(FRAMES_U32),
            &canonical_transport.commands,
            &canonical_plan,
            altered_input,
        ),
        "input coefficient mutation must change the render program digest"
    );
    assert_ne!(
        canonical_digest,
        transport_program_digest(
            RenderProgramSpec::new(FRAMES_U32),
            &canonical_transport.commands,
            &mismatched_event_plan(CaseProgram::Gain),
            INPUT_PROGRAM,
        ),
        "event timing mutation must change the render program digest"
    );
    let measurement = run_render_case(RenderCase {
        case: "baseline_max_frames_measurement",
        phase: "provisional_measurement",
        chunk: FRAMES_U32,
        attestation_evidence: "ci/fixtures/offline/offline-outcome.json#provisional-measurement-vst3",
        final_verified_input: false,
        judgment: "positive",
        descriptor: expected_descriptor(),
        program: CaseProgram::Gain,
        mismatched_attestation_digest: false,
    });
    emit_outcome(&measurement);

    let mut confirmation = None;
    if measurement.status == OutcomeStatus::Pass {
        let final_outcome = run_render_case(RenderCase {
            case: "baseline_max_frames_confirmation",
            phase: "final_confirmation",
            chunk: FRAMES_U32,
            attestation_evidence: "ci/fixtures/offline/offline-outcome.json#vst3-baseline",
            final_verified_input: true,
            judgment: "positive",
            descriptor: expected_descriptor(),
            program: CaseProgram::Gain,
            mismatched_attestation_digest: false,
        });
        emit_outcome(&final_outcome);
        confirmation = Some(final_outcome);
    } else {
        let mut not_run = outcome_shell(
            "baseline_max_frames_confirmation",
            "final_confirmation",
            FRAMES_U32,
            expected_descriptor(),
            "none",
        );
        not_run.status = OutcomeStatus::NotRun;
        not_run.failure_kind = Some("confirmation_prerequisite_failed");
        not_run.detail =
            "final attestation not issued because provisional measurement failed".to_owned();
        not_run.initial_state_sha256 = measurement.initial_state_sha256.clone();
        not_run.capture_scope = measurement.capture_scope.clone();
        not_run.capture_evidence = measurement.capture_evidence.clone();
        not_run.post_start_save_state_byte_identical =
            measurement.post_start_save_state_byte_identical;
        not_run.transport_program_sha256 = measurement.transport_program_sha256.clone();
        emit_outcome(&not_run);
    }

    let split = run_render_case(RenderCase {
        case: "callback_chunk_128_probe",
        phase: "split_probe",
        chunk: 128,
        attestation_evidence: "ci/fixtures/offline/offline-outcome.json#vst3-split-probe",
        final_verified_input: false,
        judgment: "negative",
        descriptor: expected_descriptor(),
        program: CaseProgram::Gain,
        mismatched_attestation_digest: false,
    });
    emit_outcome(&split);

    assert_eq!(
        measurement.status,
        OutcomeStatus::Pass,
        "baseline provisional measurement must match the independent oracle: {}",
        measurement.detail
    );
    let confirmation = confirmation.expect("confirmation runs after a passing measurement");
    assert_eq!(
        confirmation.status,
        OutcomeStatus::Pass,
        "final Verified confirmation render must match the independent oracle: {}",
        confirmation.detail
    );
    assert!(
        confirmation.verified_issued,
        "the passing fresh confirmation render is the only positive Verified issuance"
    );
    for outcome in [&measurement, &confirmation, &split] {
        assert_eq!(
            outcome.transport_program_digest_match,
            Some(true),
            "{} must recompute the same render program digest at runtime",
            outcome.case
        );
        assert_eq!(
            outcome.runtime_transport_program_sha256, outcome.transport_program_sha256,
            "{} runtime digest must equal the attestation/evidence digest",
            outcome.case
        );
    }
    assert_eq!(
        split.status,
        OutcomeStatus::Fail,
        "the known callback chunk 128 non-invariance must remain an explicit verification failure: {}",
        split.detail
    );
    assert_eq!(split.oracle_bit_exact, Some(false));
    assert!(
        !split.verified_issued,
        "a non-invariant split scope must never keep or issue Verified"
    );

    let missing = run_missing_artifact_case();
    emit_outcome(&missing);
    let scope_mismatch = run_scope_mismatch_case();
    emit_outcome(&scope_mismatch);
    let digest_mismatch = run_render_case(RenderCase {
        case: "render_program_digest_mismatch",
        phase: "negative_runtime_digest",
        chunk: FRAMES_U32,
        attestation_evidence: "ci/fixtures/offline/offline-outcome.json#vst3-digest-mismatch",
        final_verified_input: false,
        judgment: "negative",
        descriptor: expected_descriptor(),
        program: CaseProgram::Gain,
        mismatched_attestation_digest: true,
    });
    emit_outcome(&digest_mismatch);
    let capture_negative = run_capture_provenance_negative_case();
    emit_outcome(&capture_negative);
    let instance_mismatch = run_provenance_mismatch_case(true);
    emit_outcome(&instance_mismatch);
    let binary_mismatch = run_provenance_mismatch_case(false);
    emit_outcome(&binary_mismatch);
    let abort = run_render_case(RenderCase {
        case: "plugin_crash_abort_in_render",
        phase: "fault_injection",
        chunk: FRAMES_U32,
        attestation_evidence: "ci/fixtures/offline/offline-outcome.json#vst3-crash-abort",
        final_verified_input: false,
        judgment: "negative",
        descriptor: expected_fault_descriptor(),
        program: CaseProgram::Fault(FaultInjection::Abort),
        mismatched_attestation_digest: false,
    });
    emit_outcome(&abort);
    let exit_case = run_render_case(RenderCase {
        case: "plugin_crash_exit42_in_render",
        phase: "fault_injection",
        chunk: FRAMES_U32,
        attestation_evidence: "ci/fixtures/offline/offline-outcome.json#vst3-crash-exit42",
        final_verified_input: false,
        judgment: "negative",
        descriptor: expected_fault_descriptor(),
        program: CaseProgram::Fault(FaultInjection::Exit { code: 42 }),
        mismatched_attestation_digest: false,
    });
    emit_outcome(&exit_case);
    let hang = run_render_case(RenderCase {
        case: "plugin_timeout_hang_in_render",
        phase: "fault_injection",
        chunk: FRAMES_U32,
        attestation_evidence: "ci/fixtures/offline/offline-outcome.json#vst3-timeout-hang",
        final_verified_input: false,
        judgment: "negative",
        descriptor: expected_fault_descriptor(),
        program: CaseProgram::Fault(FaultInjection::Hang),
        mismatched_attestation_digest: false,
    });
    emit_outcome(&hang);

    assert_negative_outcome(&missing, "missing_required_input_artifact");
    assert!(
        !missing.fixture_artifact.present,
        "the missing-artifact probe must record the absent input artifact"
    );
    assert!(
        missing
            .generated_output_artifact
            .detail
            .contains("render not executed"),
        "missing input must not be conflated with a generated-output absence caused by a crash"
    );

    assert_negative_outcome(&scope_mismatch, "attestation_scope_mismatch");
    assert_eq!(scope_mismatch.preflight_rejected, Some(true));

    assert_negative_outcome(&digest_mismatch, "render_program_digest_mismatch");
    assert_eq!(digest_mismatch.transport_program_digest_match, Some(false));
    assert_ne!(
        digest_mismatch.transport_program_sha256, digest_mismatch.runtime_transport_program_sha256,
        "the negative fixture must actually diverge from the attested program digest"
    );
    assert_eq!(digest_mismatch.preflight_rejected, Some(false));
    assert!(
        digest_mismatch
            .detail
            .contains("runtime gate stopped before render"),
        "digest mismatch must fail closed before the render uses the stale attestation"
    );

    assert_eq!(
        capture_negative.status,
        OutcomeStatus::Pass,
        "capture provenance negative matrix must reject promotion explicitly: {}",
        capture_negative.detail
    );
    assert!(!capture_negative.verified_issued);

    assert_negative_outcome(&instance_mismatch, "provenance_instance_mismatch");
    assert_eq!(
        instance_mismatch
            .provenance
            .as_ref()
            .and_then(|p| p.instance_binding_match),
        Some(false),
        "the same binary's second instance must not satisfy the measurement instance binding"
    );
    assert_negative_outcome(&binary_mismatch, "provenance_binary_mismatch");
    assert_eq!(
        binary_mismatch
            .provenance
            .as_ref()
            .and_then(|p| p.artifact_match),
        Some(false),
        "a different binary digest must not satisfy the measured artifact identity"
    );

    assert_negative_outcome(&abort, "plugin_crash_abort");
    assert!(
        abort.crash_timeout.exit_code.is_some() || abort.crash_timeout.exit_signal.is_some(),
        "abort must carry an exit code or signal observation"
    );
    assert!(abort.crash_timeout.failure_cause.is_some());

    assert_negative_outcome(&exit_case, "plugin_crash_exit");
    assert_eq!(exit_case.crash_timeout.exit_code, Some(42));
    assert!(exit_case.crash_timeout.failure_cause.is_some());

    assert_negative_outcome(&hang, "plugin_timeout_hang");
    assert_eq!(
        hang.crash_timeout.failure_cause,
        Some(FailureCause::Timeout)
    );
    assert_eq!(hang.crash_timeout.command_timeout_ms, Some(500));
    assert!(
        matches!(
            hang.crash_timeout.control_probe,
            Some(Err(HostError::CommandTimeout))
        ),
        "the bounded post-render control probe must be the timeout observation seam"
    );

    for outcome in [&abort, &exit_case, &hang] {
        assert_ne!(
            outcome.failure_kind,
            Some("missing_required_input_artifact"),
            "crash/timeout outcomes must not be collapsed into missing-artifact outcomes"
        );
        assert!(
            outcome.transport_program_sha256.is_some(),
            "the fault event program digest ties the injection to the render-time process block"
        );
    }
}
