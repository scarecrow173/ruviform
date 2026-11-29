//! rf#1071 AC4-7 offline-render verification harness for the real ABI
//! VST3 `test_stateful` fixture, served out-of-process by
//! `ruviform-plugin-test-vst3-l1-runner`.
//!
//! The test is `#[ignore]`-gated and feature-gated like the other L1
//! suites: `mise run test-l1-real-plugin` builds the fixture cdylib and
//! runner deterministically, then selects this target with `--ignored`.
//! Missing artifacts are assertion failures, never silent skips.
//!
//! ## Attestation phasing
//!
//! `PreparedRender` correctly refuses a node whose offline support is
//! not `Verified`, while evidence exists only after a render. The
//! harness therefore separates a test-local *provisional measurement*
//! input from the final attestation record. The provisional input is
//! never recorded as evidence. Only when the measurement render matches
//! the independent oracle bit-for-bit does the harness mint the final
//! scoped attestation and run a fresh confirmation render through the
//! production scan/load/instantiate/activate/start/attach/graph/render
//! path. A mismatch or L1 submit anomaly leaves the case `Failed` and no
//! final `Verified` outcome is emitted.

#![cfg(feature = "l1-runner")]

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ruviform_audio::render::{
    FeedContext, InputFeeder, OutputFacts, PreparedRender, RenderOutput, RenderSpec,
    RenderTransport, StagedCommand, TailSpec, render,
};
use ruviform_audio::typed::{
    CompilerConfig, DEFAULT_ALIGNMENT, NodeEvent, OfflineRenderSupport, Slot,
};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, OfflineHostMode, OfflinePluginAbi, OfflinePluginArtifact,
    OfflineRenderAttestation, OfflineRenderEvidenceRef, OfflineRenderScope, PluginNodeFactory,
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
    ScheduleBudget, ScheduledEvent, TimeBase, TransportCommand, TransportPlanBuilder,
    TransportScheduler,
};
use ruviform_media_io::{Encoder, Error as MediaError, Frame, Muxer, Packet, StreamInfo};
use ruviform_plugin_core::{
    BusDescriptor, BusDirection, BusRole, EventKind, ParamEvent, ParamId, ParamValue,
    PluginDescriptor, ProcessConfig,
};
use ruviform_plugin_host::{
    DiagnosticQuery, EndpointBounds, HostCommand, HostError, HostReply, OutOfProcessSpec,
    PluginHandle, PluginHost,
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
const OUTCOME_SCHEMA: &str = "rf1071-offline-outcome/1";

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

fn expected_id() -> &'static str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let cid = vst3::uid(0x8D2F_6B94, 0xA1C5_3E07, 0xF4B8_9D26, 0xC7E3_5A81);
    let mut out = String::with_capacity(32);
    for &byte in &cid {
        let byte = byte.cast_unsigned();
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    String::leak(out)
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

fn runner_program() -> OsString {
    let path = PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-test-vst3-l1-runner"));
    assert!(
        path.is_file(),
        "L1 runner missing at {} — `mise run test-l1-real-plugin` builds it",
        path.display()
    );
    path.into_os_string()
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-test-vst3-l1-runner"))
        .parent()
        .expect("the runner lives under target/<profile>/")
        .join(fixture_lib_name())
}

fn assert_fixture_present() -> PathBuf {
    let path = fixture_path();
    assert!(
        path.is_file(),
        "fixture cdylib missing: {} — `mise run test-l1-real-plugin` builds it",
        path.display()
    );
    path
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

fn input_sample(channel: usize, position: usize) -> f32 {
    let bucket = u8::try_from((position * 7 + channel * 31) % 97).unwrap();
    (f32::from(bucket) / 97.0) * 1.5 - 0.75
}

struct SignalFeeder;

impl InputFeeder for SignalFeeder {
    fn feed(&mut self, _port: PortId, ctx: &FeedContext, slot: &mut Slot) {
        let pos = usize::try_from(ctx.position_ticks.max(0)).unwrap_or(0);
        for ch in 0..usize::from(slot.channels) {
            let Some(plane) = slot.data.channel_mut(ch) else {
                continue;
            };
            for (j, dst) in plane[..ctx.frames].iter_mut().enumerate() {
                *dst = input_sample(ch, pos + j);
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
        let dir = std::env::temp_dir().join(format!(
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

fn canonical_transport_program(chunk: u32) -> String {
    let mut out = format!(
        "rf1071-transport-program-v1\nsample_rate={RATE}\nrange={RANGE_START}..{RANGE_END}\ntail=Known({TAIL_FRAMES})\njob=0..{JOB_END}\ncallback_chunk={chunk}\ninput=((p*7+ch*31)%97)/97*1.5-0.75\ninitial_gain_plain=1.0\nevents="
    );
    for ev in gain_events() {
        write!(
            out,
            "({},{},0x{:016x})",
            ev.frame,
            ev.sequence,
            ev.normalized.to_bits()
        )
        .unwrap();
    }
    out.push('\n');
    out
}

fn initial_state_digest(blob: &[u8]) -> String {
    sha256_hex(blob)
}

fn transport_digest(chunk: u32) -> String {
    sha256_hex(canonical_transport_program(chunk).as_bytes())
}

fn git_revision() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map_or_else(|| "unknown-revision".to_owned(), |s| s.trim().to_owned())
}

fn make_scope(
    cfg: &AttachConfig,
    artifact_sha256: &str,
    initial_digest: &str,
    chunk: u32,
) -> OfflineRenderScope {
    OfflineRenderScope {
        plugin_id: expected_descriptor().id.to_owned(),
        plugin_version: expected_descriptor().version.to_owned(),
        artifact: OfflinePluginArtifact::BinarySha256(artifact_sha256.to_owned()),
        abi: OfflinePluginAbi::Vst3,
        host_mode: OfflineHostMode::L1,
        adapter_revision: git_revision(),
        buses: cfg.buses.clone(),
        port_format: cfg.port_format,
        bounds: cfg.bounds,
        process_config: cfg.process_config,
        frame_base: cfg.frame_base,
        policy: cfg.policy,
        budget: cfg.budget,
        live_input: false,
        latency_frames: L1_LATENCY,
        initial_state_sha256: initial_digest.to_owned(),
        transport_program_sha256: transport_digest(chunk),
        tail: TailSpec::Known(TAIL_FRAMES),
    }
}

fn evidence_ref(artifact: &str) -> OfflineRenderEvidenceRef {
    OfflineRenderEvidenceRef {
        artifact: artifact.to_owned(),
        oracle: ORACLE_NAME.to_owned(),
    }
}

fn install_gain_program(control: &mut ruviform_audio_plugin_bridge::PluginNodeControl) {
    let mut builder = TransportPlanBuilder::<EventKind>::new(frame_base(), PlanGeneration::new(1));
    for ev in gain_events() {
        builder
            .event(
                MediaTime::new(i64::try_from(ev.frame).unwrap(), frame_base()),
                ev.sequence,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(0),
                    value: ParamValue::new(ev.normalized).unwrap(),
                }),
            )
            .unwrap();
    }
    control
        .install_plan(Arc::new(builder.build()), 0)
        .expect("install gain plan");
    control
        .request(TransportCommand::Play, 0)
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

struct PhaseOutcome {
    case: &'static str,
    phase: &'static str,
    chunk: u32,
    status: &'static str,
    detail: String,
    oracle_bit_exact: Option<bool>,
    verified_issued: bool,
    frames_emitted: Option<u64>,
    passthrough_submits: Option<u64>,
    dropped_submits: Option<u64>,
    results_failed_observed: Option<u64>,
    results_dropped: Option<u64>,
    latency_frames: u32,
    initial_state_sha256: String,
    transport_program_sha256: String,
    artifact_sha256: String,
}

#[expect(
    clippy::too_many_lines,
    reason = "the phase is one linear production lifecycle: host setup, attach, graph compile, render, then oracle evaluation"
)]
fn run_phase(
    case: &'static str,
    phase: &'static str,
    chunk: u32,
    attestation_evidence: &str,
    final_verified_input: bool,
) -> PhaseOutcome {
    assert_fixture_present();
    let artifact_path = fixture_path();
    let artifact_bytes = std::fs::read(&artifact_path).expect("read fixture artifact");
    let artifact_sha256 = sha256_hex(&artifact_bytes);

    let mut host = PluginHost::new();
    let mut out_of_process = OutOfProcessSpec::new(expected_descriptor(), runner_program());
    // The L1 data plane is asynchronous. The larger scoped lookahead keeps
    // the strict-alternation ring deep enough for an offline sequential
    // drive without sleeping or weakening the RT path; any remaining drop
    // is a failure of this scope, not evidence to absorb.
    out_of_process.lookahead_blocks = LOOKAHEAD_BLOCKS;
    host.register_out_of_process(out_of_process).unwrap();
    let handle = instantiate(&mut host, expected_descriptor().id);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    assert_eq!(host.latency_frames(handle), Some(L1_LATENCY));

    let initial_blob = match host.execute(HostCommand::SaveState { handle }).unwrap() {
        HostReply::State { bytes } => bytes,
        other => panic!("unexpected save-state reply: {other:?}"),
    };
    assert_eq!(component_gain(&initial_blob), 1.0);
    let initial_digest = initial_state_digest(&initial_blob);
    let cfg = attach_config();
    let scope = make_scope(&cfg, &artifact_sha256, &initial_digest, chunk);
    let attestation =
        OfflineRenderAttestation::verified(scope.clone(), evidence_ref(attestation_evidence))
            .expect("scope is well-formed");
    let attached = attach_with_offline_attestation(&mut host, handle, &cfg, &attestation)
        .expect("attach with scoped attestation");
    let mut control = attached.control;
    install_gain_program(&mut control);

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
    prepared.validate_offline_capabilities().unwrap();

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
    let spec = RenderSpec {
        sample_rate: rate(),
        layout: ChannelLayout::Stereo,
        output_port: sink_ports[0],
        range_start: RANGE_START,
        range_end: RANGE_END,
        tail: TailSpec::Known(TAIL_FRAMES),
        job_start: 0,
        job_end: JOB_END,
        callback_chunk: chunk,
    };
    let (_scratch, dest) = Scratch::new(case);
    let captured = Arc::new(Mutex::new(Captured::default()));
    let render_result = render(
        &mut prepared,
        &mut transport,
        &spec,
        &mut SignalFeeder,
        capture_output(&dest, Arc::clone(&captured)),
        &Progress::new(),
        &CancellationToken::new(),
        &mut no_events,
    );

    let counters = host.audio_counters(handle);
    let mut status = "Failed";
    let detail;
    let mut oracle_bit_exact = None;
    let mut frames_emitted = None;
    match render_result {
        Err(error) => {
            detail = format!("render error: {error}");
        }
        Ok(receipt) => {
            frames_emitted = Some(receipt.frames_emitted);
            let got = captured.lock().unwrap();
            let expected = oracle_planes();
            let exact = got.planes.len() == 2
                && got.planes.iter().zip(expected.iter()).all(|(a, e)| {
                    a.len() == e.len() && a.iter().zip(e).all(|(x, y)| x.to_bits() == y.to_bits())
                });
            oracle_bit_exact = Some(exact);
            if !exact {
                let mut first_mismatch = None;
                'outer: for (ch, expected_plane) in expected.iter().enumerate() {
                    for (i, (a, e)) in got.planes[ch].iter().zip(expected_plane).enumerate() {
                        if a.to_bits() != e.to_bits() {
                            first_mismatch = Some((ch, i, *a, *e));
                            break 'outer;
                        }
                    }
                }
                detail = format!("oracle mismatch: {first_mismatch:?}");
            } else if receipt.frames_emitted != TOTAL_EMITTED {
                detail = format!(
                    "emitted frame count {} != {TOTAL_EMITTED}",
                    receipt.frames_emitted
                );
            } else if counters.is_some_and(|c| {
                c.dropped_submits != 0
                    || c.results_failed_observed != 0
                    || c.results_dropped != 0
                    || c.passthrough_submits != u64::from(LOOKAHEAD_BLOCKS)
            }) {
                detail = format!("L1 counter anomaly: {counters:?}");
            } else {
                status = "Pass";
                detail = "bit-exact oracle match with matched L1 blocks".to_owned();
            }
        }
    }

    PhaseOutcome {
        case,
        phase,
        chunk,
        status,
        detail,
        oracle_bit_exact,
        verified_issued: final_verified_input && status == "Pass",
        frames_emitted,
        passthrough_submits: counters.map(|c| c.passthrough_submits),
        dropped_submits: counters.map(|c| c.dropped_submits),
        results_failed_observed: counters.map(|c| c.results_failed_observed),
        results_dropped: counters.map(|c| c.results_dropped),
        latency_frames: L1_LATENCY,
        initial_state_sha256: initial_digest,
        transport_program_sha256: scope.transport_program_sha256,
        artifact_sha256,
    }
}

fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn opt_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn opt_bool(value: Option<bool>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn outcome_json(outcome: &PhaseOutcome) -> String {
    format!(
        "{{\"schema\":\"{OUTCOME_SCHEMA}\",\"abi\":\"vst3\",\"host_mode\":\"L1\",\"plugin_id\":\"{}\",\"plugin_version\":\"0.0.0\",\"case\":\"{}\",\"phase\":\"{}\",\"callback_chunk\":{},\"process_config\":{{\"sample_rate\":48000,\"min_frames\":1,\"max_frames\":8192,\"channels\":2}},\"lookahead_blocks\":64,\"range\":{{\"start\":0,\"end\":4096}},\"live_input\":false,\"status\":\"{}\",\"detail\":\"{}\",\"oracle\":{{\"name\":\"{ORACLE_NAME}\",\"bit_exact\":{}}},\"verified_issued\":{},\"frames_emitted\":{},\"latency_frames\":{},\"tail_spec\":\"Known({TAIL_FRAMES})\",\"initial_state\":{{\"method\":\"production SaveState immediately after StartProcessing before audio; documented default plain gain 1.0; canonical serialization is the byte-exact production blob\",\"sha256\":\"{}\"}},\"transport_program_sha256\":\"{}\",\"artifact\":{{\"kind\":\"BinarySha256\",\"sha256\":\"{}\",\"path\":\"{}\"}},\"adapter_revision\":\"{}\",\"counters\":{{\"passthrough_submits\":{},\"dropped_submits\":{},\"results_failed_observed\":{},\"results_dropped\":{}}}}}",
        json_escape(expected_descriptor().id),
        outcome.case,
        outcome.phase,
        outcome.chunk,
        outcome.status,
        json_escape(&outcome.detail),
        opt_bool(outcome.oracle_bit_exact),
        outcome.verified_issued,
        opt_u64(outcome.frames_emitted),
        outcome.latency_frames,
        outcome.initial_state_sha256,
        outcome.transport_program_sha256,
        outcome.artifact_sha256,
        json_escape(&fixture_path().display().to_string()),
        git_revision(),
        opt_u64(outcome.passthrough_submits),
        opt_u64(outcome.dropped_submits),
        opt_u64(outcome.results_failed_observed),
        opt_u64(outcome.results_dropped),
    )
}

fn emit_outcome(outcome: &PhaseOutcome) {
    let _ = writeln!(
        std::io::stderr(),
        "RF1071_OUTCOME_JSON={}",
        outcome_json(outcome)
    );
}

#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and l1-runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_stateful_offline_render_verification_harness() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let measurement = run_phase(
        "baseline_max_frames_measurement",
        "provisional_measurement",
        FRAMES_U32,
        "evidence/rf1071/offline-outcome.json#provisional-measurement-vst3",
        false,
    );
    emit_outcome(&measurement);

    let mut confirmation = None;
    if measurement.status == "Pass" {
        let final_outcome = run_phase(
            "baseline_max_frames_confirmation",
            "final_confirmation",
            FRAMES_U32,
            "evidence/rf1071/offline-outcome.json#vst3-baseline",
            true,
        );
        emit_outcome(&final_outcome);
        confirmation = Some(final_outcome);
    } else {
        emit_outcome(&PhaseOutcome {
            case: "baseline_max_frames_confirmation",
            phase: "final_confirmation",
            chunk: FRAMES_U32,
            status: "NotRun",
            detail: "final attestation not issued because provisional measurement failed"
                .to_owned(),
            oracle_bit_exact: None,
            verified_issued: false,
            frames_emitted: None,
            passthrough_submits: None,
            dropped_submits: None,
            results_failed_observed: None,
            results_dropped: None,
            latency_frames: L1_LATENCY,
            initial_state_sha256: measurement.initial_state_sha256.clone(),
            transport_program_sha256: measurement.transport_program_sha256.clone(),
            artifact_sha256: measurement.artifact_sha256.clone(),
        });
    }

    let split = run_phase(
        "callback_chunk_128_probe",
        "split_probe",
        128,
        "evidence/rf1071/offline-outcome.json#vst3-split-probe",
        false,
    );
    emit_outcome(&split);

    assert_eq!(
        measurement.status, "Pass",
        "baseline provisional measurement must match the independent oracle"
    );
    assert_eq!(
        confirmation
            .expect("confirmation runs after a passing measurement")
            .status,
        "Pass",
        "final Verified confirmation render must match the independent oracle"
    );
    if split.oracle_bit_exact == Some(false) {
        assert!(
            !split.verified_issued,
            "a non-invariant split scope must never keep or issue Verified"
        );
    }
}
