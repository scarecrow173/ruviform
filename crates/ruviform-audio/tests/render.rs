//! Issue #198 sequential offline render — OF-01..OF-06 acceptance
//! evidence. OF-07 (command evidence) is recorded in the task doc.
//!
//! Test doubles: `CaptureEncoder` records emitted `AudioFrame`s
//! instead of writing a container, `NullMuxer` accepts any packet,
//! `FailSink` injects write/flush failures inside the muxer's sink.

mod common;

use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Chain, MockDsp, MockFactory, chain, config, validate};
use ruviform_audio::render::{
    FeedContext, InputFeeder, OutputFacts, PreflightError, PreparedRender, RenderError,
    RenderOutput, RenderReceipt, RenderSpec, RenderTransport, SilentFeeder, StagedCommand,
    TailEvidence, TailSpec, render,
};
use ruviform_audio::typed::{
    Compiler, GraphProcessor, GraphRuntime, NodeEvent, NodeIo, OfflineRenderSupport, Slot,
};
use ruviform_audio_core::{ChannelLayout, SampleFormat, SampleRate};
use ruviform_exec::{CancellationToken, Progress};
use ruviform_graph::PortId;
use ruviform_io_file::{
    Durability, DurabilityEvidence, PublishEffect, PublishFailure, PublishMode, PublishOptions,
    PublishReceipt, SealedFile, StagedFile, TempState,
};
use ruviform_io_wav::WavOutputSpec;
use ruviform_media_core::{
    BeatPosition, BlockContract, DeliveryPolicy, EngineFrame, InBlockTransportSupport,
    MediaDuration, MediaRange, MediaTime, PlanGeneration, ScheduleBudget, ScheduledEvent,
    TempoEvent, TempoMapBuilder, TempoMapRevision, TimeBase, TransportCommand, TransportPlan,
    TransportPlanBuilder, TransportScheduler,
};
use ruviform_media_io::{
    CodecFormat, Decoder, Demuxer, Encoder, Error as MediaError, ErrorKind, Frame, Muxer, Packet,
    StreamInfo,
};
use ruviform_rt::RtContext;

/// The no-overwrite publish contract: refuse an existing destination,
/// require atomic visibility, and require file + directory durability.
const NO_OVERWRITE: PublishOptions =
    PublishOptions::new(PublishMode::CreateNew, Durability::FileAndDirectorySync);

const RATE: u32 = 48_000;

fn rate() -> SampleRate {
    SampleRate::new(RATE).unwrap()
}

fn base() -> TimeBase {
    rate().time_base()
}

fn mt(ticks: i64) -> MediaTime {
    MediaTime::new(ticks, base())
}

/// Deterministic boundary-input signal: channel `c`, position `p` →
/// a bounded repeating pattern (values in (-0.75, 0.75)).
#[allow(clippy::cast_precision_loss)]
fn signal(channels: usize, len: usize) -> Vec<Vec<f32>> {
    (0..channels)
        .map(|c| {
            (0..len)
                .map(|p| (((p * 7 + c * 31) % 97) as f32 / 97.0) * 1.5 - 0.75)
                .collect()
        })
        .collect()
}

/// Block-partition-invariant stateful DSP: `y[n] = 0.5·y[n-1] + x[n]`
/// per channel — output depends on full input history yet is identical
/// for any legal block split. `latency` is *declared* to the plan
/// (the PDC offset the driver's `position - latency` emit math
/// implements) without itself shifting produced samples.
struct OnePole {
    latency: u32,
    support: OfflineRenderSupport,
    state: [f32; 8],
}

impl OnePole {
    fn new(latency: u32) -> Self {
        Self {
            latency,
            support: OfflineRenderSupport::Verified,
            state: [0.0; 8],
        }
    }
}

impl GraphProcessor for OnePole {
    fn latency(&self) -> u32 {
        self.latency
    }

    fn offline_support(&self) -> OfflineRenderSupport {
        self.support
    }

    fn process(&mut self, io: &mut NodeIo<'_>, _ctx: &RtContext) {
        let input = io.input(0);
        for o in 0..io.outputs() {
            let Some(mut out) = io.output(o) else {
                continue;
            };
            for (ch, state) in self
                .state
                .iter_mut()
                .enumerate()
                .take(out.channels().min(8))
            {
                let Some(plane) = out.channel_mut(ch) else {
                    continue;
                };
                let src = input.as_ref().and_then(|v| v.channel(ch));
                for (i, d) in plane.iter_mut().enumerate() {
                    *state = *state * 0.5 + src.map_or(0.0, |s| s[i]);
                    *d = *state;
                }
            }
        }
    }
}

/// Feeds `signal[c][position + j]` into the boundary input slot.
struct SignalFeeder {
    data: Vec<Vec<f32>>,
}

impl InputFeeder for SignalFeeder {
    fn feed(&mut self, _port: PortId, ctx: &FeedContext, slot: &mut Slot) {
        let pos = usize::try_from(ctx.position_ticks.max(0)).unwrap_or(0);
        for ch in 0..usize::from(slot.channels) {
            let Some(plane) = slot.data.channel_mut(ch) else {
                continue;
            };
            let src = &self.data[ch.min(self.data.len() - 1)];
            for (j, d) in plane[..ctx.frames].iter_mut().enumerate() {
                *d = src.get(pos + j).copied().unwrap_or(0.0);
            }
        }
    }
}

/// Captured emission evidence: appended channel planes and the pts of
/// each emitted run.
#[derive(Default)]
struct Captured {
    planes: Vec<Vec<f32>>,
    runs: Vec<(i64, usize)>,
}

/// Encoder that copies `AudioFrame` planes into `out` and yields no
/// packets — the semantic-path sink for OF-01..OF-04.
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
            for (c, plane) in out.planes.iter_mut().enumerate() {
                plane.extend_from_slice(buffer.channel(c).unwrap());
            }
        }
        Ok(())
    }

    fn receive_packet(&mut self) -> ruviform_media_io::Result<Option<Packet>> {
        Ok(None)
    }
}

/// Muxer that accepts every packet and finishes cleanly.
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

/// `null_muxer` as a plain `fn` — a function item satisfies the
/// driver's `for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn
/// Muxer + 'a>, _>` bound at any call site without closure inference.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the driver bound requires a fallible constructor"
)]
fn null_muxer(_staged: &mut StagedFile) -> Result<Box<dyn Muxer + '_>, MediaError> {
    Ok(Box::new(NullMuxer {
        streams: Vec::new(),
    }))
}

/// Sink wrapper that fails `write` once `budget` bytes have been
/// accepted, and/or `flush` unconditionally — deterministic
/// `Output`/`Finalize` injection. It borrows the staged file, so
/// bytes accepted before the failure still land in the staged temp.
struct FailSink<'a> {
    inner: &'a mut StagedFile,
    written: u64,
    budget: u64,
    fail_flush: bool,
}

impl Write for FailSink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() as u64 > self.budget {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "injected disk full",
            ));
        }
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.fail_flush {
            return Err(std::io::Error::other("injected flush failure"));
        }
        self.inner.flush()
    }
}

impl Seek for FailSink<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn prepared(c: &Chain, dsp: impl GraphProcessor + 'static) -> PreparedRender {
    let g = validate(&c.spec);
    let mut factory = MockFactory::default();
    factory.pending.insert(c.proc, Box::new(dsp));
    PreparedRender::compile(&g, &mut factory, config(768), 8, 64).expect("compile")
}

fn transport<P>(max_frames: u32) -> RenderTransport<P> {
    RenderTransport {
        scheduler: TransportScheduler::new(
            base(),
            BlockContract::new(1, max_frames, InBlockTransportSupport::Unknown),
            DeliveryPolicy::Exact,
            ScheduleBudget::default(),
        ),
        commands: Vec::new(),
        plans: Vec::new(),
    }
}

/// Stages `Play` at `frame` (position anchor starts at 0).
fn play_at<P>(t: &mut RenderTransport<P>, frame: u64) {
    let epoch = t.scheduler.epoch();
    t.commands.push(StagedCommand {
        command: TransportCommand::Play,
        due: EngineFrame::new(epoch, frame),
    });
}

fn spec(c: &Chain, range: (u64, u64), tail: TailSpec, job: (u64, u64), chunk: u32) -> RenderSpec {
    RenderSpec {
        sample_rate: rate(),
        layout: ChannelLayout::Stereo,
        output_port: c.sink_in,
        range_start: range.0,
        range_end: range.1,
        tail,
        job_start: job.0,
        job_end: job.1,
        callback_chunk: chunk,
    }
}

type VerifyFn = fn(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>;
type MuxerCtor = for<'a> fn(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>;
type PublishFn = fn(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>;

/// A render bundle whose output lands in `captured` via the
/// `CaptureEncoder`/`NullMuxer` pair; the staged file still exists on
/// disk (a real `StagedFile` over a real temp file).
fn capture_output(
    dest: &Path,
    captured: Arc<Mutex<Captured>>,
    options: PublishOptions,
) -> RenderOutput<MuxerCtor, VerifyFn, PublishFn> {
    RenderOutput {
        staged: StagedFile::create(dest).expect("staged file"),
        make_muxer: null_muxer,
        encoder: Box::new(CaptureEncoder { out: captured }),
        publish_options: options,
        verify: None,
        publish: SealedFile::publish,
    }
}

fn no_events(_: &ScheduledEvent<u32>, _: u64) -> Option<NodeEvent> {
    None
}

/// Unique scratch dir under the configured test fixture root, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> (Self, PathBuf) {
        let dir = ruviform_test_support::test_tmp_dir().join(format!(
            "rvf-render-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out.wav");
        (Self(dir), dest)
    }

    /// Leftover `.rvf-tmp-*` files — must be zero after every outcome.
    fn leftover_temps(&self) -> usize {
        std::fs::read_dir(&self.0).map_or(0, |it| {
            it.filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().contains(".rvf-tmp-"))
                .count()
        })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------------
// OF-01: stateful fixture, continuous vs 64/128/256 block sizes.
// ------------------------------------------------------------------

#[test]
fn of01_block_size_invariance() {
    let c = chain();
    let len = 768usize;
    let feeder_signal = || SignalFeeder {
        data: signal(2, len),
    };

    let mut references: Vec<Vec<Vec<f32>>> = Vec::new();
    for max in [768u32, 64, 128, 256] {
        let (_scratch, dest) = Scratch::new("of01");
        let mut p = prepared(&c, OnePole::new(0));
        let mut t = transport::<u32>(max);
        play_at(&mut t, 0);
        let sp = spec(&c, (0, len as u64), TailSpec::None, (0, len as u64), 0);
        let captured = Arc::new(Mutex::new(Captured::default()));
        let progress = Progress::new();
        let receipt = render(
            &mut p,
            &mut t,
            &sp,
            &mut feeder_signal(),
            capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
            &progress,
            &CancellationToken::new(),
            &mut no_events,
        )
        .expect("render succeeds");
        assert_eq!(receipt.frames_emitted, len as u64);
        assert_eq!(receipt.tail_evidence, TailEvidence::None);
        assert_eq!(progress.completed(), len as u64);
        let planes = captured.lock().unwrap().planes.clone();
        references.push(planes);
    }
    for (i, planes) in references.iter().enumerate().skip(1) {
        assert_eq!(
            planes, &references[0],
            "block variant {i} diverges from the continuous render"
        );
    }
}

// ------------------------------------------------------------------
// OF-02: mid-stream start, preroll, PDC, and known tail select the
// exact emitted frame window.
// ------------------------------------------------------------------

#[test]
fn of02_midstream_preroll_pdc_tail() {
    let c = chain();
    let len = 1_024usize;
    let feeder_signal = || SignalFeeder {
        data: signal(2, len + 256),
    };

    // Reference: full-range latency-0 render — emitted[p] = dsp(p).
    let reference = {
        let (_scratch, dest) = Scratch::new("of02-ref");
        let mut p = prepared(&c, OnePole::new(0));
        let mut t = transport::<u32>(128);
        play_at(&mut t, 0);
        let sp = spec(&c, (0, len as u64), TailSpec::None, (0, len as u64), 0);
        let captured = Arc::new(Mutex::new(Captured::default()));
        render(
            &mut p,
            &mut t,
            &sp,
            &mut feeder_signal(),
            capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
            &Progress::new(),
            &CancellationToken::new(),
            &mut no_events,
        )
        .unwrap();
        let captured = Arc::into_inner(captured).unwrap();
        captured.into_inner().unwrap().planes
    };

    // (a) Mid-stream range [200, 600): positions 0..200 are processed
    // as warm-up but never emitted — emitted samples equal the
    // reference's [200, 600) window exactly (preroll preserves state).
    {
        let (_scratch, dest) = Scratch::new("of02-mid");
        let mut p = prepared(&c, OnePole::new(0));
        let mut t = transport::<u32>(128);
        play_at(&mut t, 0);
        let sp = spec(&c, (200, 600), TailSpec::None, (0, 600), 0);
        let captured = Arc::new(Mutex::new(Captured::default()));
        let receipt = render(
            &mut p,
            &mut t,
            &sp,
            &mut feeder_signal(),
            capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
            &Progress::new(),
            &CancellationToken::new(),
            &mut no_events,
        )
        .unwrap();
        assert_eq!(receipt.frames_emitted, 400);
        let got = captured.lock().unwrap();
        assert_eq!(got.runs.first().unwrap().0, 200, "first emitted pts");
        for (got_plane, ref_plane) in got.planes.iter().zip(&reference) {
            assert_eq!(*got_plane, ref_plane[200..600].to_vec());
        }
    }

    // (b) PDC + tail: declared latency L = 96 → the first L processed
    // frames are warm-up (positions −L..0 never emitted) and
    // emitted[p] = dsp(p + L); a known 64-frame tail extends the
    // emitted window to range_end + 64.
    {
        const L: u64 = 96;
        let (_scratch, dest) = Scratch::new("of02-pdc");
        let mut p = prepared(&c, OnePole::new(u32::try_from(L).unwrap()));
        let mut t = transport::<u32>(128);
        play_at(&mut t, 0);
        let sp = spec(&c, (0, 512), TailSpec::Known(64), (0, 512 + L + 64), 0);
        let captured = Arc::new(Mutex::new(Captured::default()));
        let receipt = render(
            &mut p,
            &mut t,
            &sp,
            &mut feeder_signal(),
            capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
            &Progress::new(),
            &CancellationToken::new(),
            &mut no_events,
        )
        .unwrap();
        assert_eq!(receipt.frames_emitted, 512 + 64);
        assert_eq!(receipt.tail_evidence, TailEvidence::Known);
        assert_eq!(receipt.range_end_with_tail, 512 + 64);
        let got = captured.lock().unwrap();
        assert_eq!(got.runs.first().unwrap().0, 0);
        let l = usize::try_from(L).unwrap();
        for (got_plane, ref_plane) in got.planes.iter().zip(&reference) {
            assert_eq!(
                *got_plane,
                ref_plane[l..l + 512 + 64].to_vec(),
                "PDC-aligned emission"
            );
        }
    }
}

// ------------------------------------------------------------------
// OF-03: plan install (tempo map), loop boundary, and same-frame
// events process in transport order.
// ------------------------------------------------------------------

#[test]
fn of03_events_loop_transport_order() {
    let c = chain();
    let len = 768usize;
    let feeder_signal = || SignalFeeder {
        data: signal(2, len + 512),
    };
    let render_log = Arc::new(Mutex::new(Vec::<String>::new()));

    let mut tempo = TempoMapBuilder::new();
    tempo.add_tempo_event(TempoEvent::at(BeatPosition::ZERO, 120_000));
    let tempo_map = Arc::new(tempo.build().expect("tempo map"));

    let mut builder = TransportPlanBuilder::<f32>::new(base(), PlanGeneration::new(1))
        .with_tempo_map(Arc::clone(&tempo_map), TempoMapRevision::new(1));
    // Same-position events, source_sequence 0 then 1 → sequential.
    builder.event(mt(192), 0, 3.0).unwrap();
    builder.event(mt(192), 1, 7.0).unwrap();
    // Inside the loop region → fires once per loop occurrence.
    builder.event(mt(300), 2, 5.0).unwrap();
    let plan: Arc<TransportPlan<f32>> = Arc::new(builder.build());

    let (_scratch, dest) = Scratch::new("of03");
    let mut p = prepared(
        &c,
        MockDsp::new(0, 1.0, Arc::clone(&render_log)).with_support(OfflineRenderSupport::Verified),
    );
    let mut t = transport::<f32>(128);
    let epoch = t.scheduler.epoch();
    t.plans.push((plan, EngineFrame::new(epoch, 0)));
    play_at(&mut t, 0);
    t.commands.push(StagedCommand {
        command: TransportCommand::SetLoop(MediaRange::new(
            mt(256),
            MediaDuration::new(256, base()),
        )),
        due: EngineFrame::new(epoch, 0),
    });
    let sp = spec(&c, (0, len as u64), TailSpec::None, (0, len as u64), 0);
    let node = c.proc;
    let mut map_event = move |ev: &ScheduledEvent<f32>, generation: u64| {
        Some(NodeEvent {
            generation,
            node,
            opcode: 0,
            value: ev.payload,
        })
    };
    render(
        &mut p,
        &mut t,
        &sp,
        &mut feeder_signal(),
        capture_output(
            &dest,
            Arc::new(Mutex::new(Captured::default())),
            NO_OVERWRITE,
        ),
        &Progress::new(),
        &CancellationToken::new(),
        &mut map_event,
    )
    .unwrap();

    let log = render_log.lock().unwrap();
    let events: Vec<&str> = log
        .iter()
        .filter_map(|l| l.strip_prefix("event:"))
        .collect();
    assert_eq!(
        events,
        ["gen=1:v=3", "gen=1:v=7", "gen=1:v=5", "gen=1:v=5"],
        "same-frame order, then loop-occurrence repeats"
    );
}

// ------------------------------------------------------------------
// OF-04: render instance independence + capability preflight rejects
// before any output is created.
// ------------------------------------------------------------------

#[test]
fn of04_live_independence_and_capability_gate() {
    let c = chain();
    let g = validate(&c.spec);

    // A "live" runtime on the same graph — its own instance + log.
    let live_log = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut live_factory = MockFactory::default();
    live_factory.pending.insert(
        c.proc,
        Box::new(MockDsp::new(0, 1.0, Arc::clone(&live_log))),
    );
    let (mut live_graph, mut live_rt) = GraphRuntime::new(&config(768), 8, 64);
    let compiled = Compiler::new(config(768))
        .compile(
            &g,
            &mut live_factory,
            live_graph.registry(),
            live_graph.allocator(),
            live_graph.generation() + 1,
        )
        .unwrap();
    live_graph.publish(compiled).unwrap();
    let ctx = RtContext::mint();
    let warmup = [vec![0.1f32; 64], vec![0.1f32; 64]];
    let refs: Vec<&[f32]> = warmup.iter().map(Vec::as_slice).collect();
    common::feed(&mut live_rt, c.src_out, &refs);
    live_rt.process(64, &ctx).unwrap();
    let live_len = live_log.lock().unwrap().len();

    // Render against a different instance of the same node.
    let render_log = Arc::new(Mutex::new(Vec::<String>::new()));
    let (_scratch, dest) = Scratch::new("of04");
    let mut prep = prepared(
        &c,
        MockDsp::new(0, 2.0, Arc::clone(&render_log)).with_support(OfflineRenderSupport::Verified),
    );
    let mut tr = transport::<u32>(128);
    play_at(&mut tr, 0);
    let sp = spec(&c, (0, 256), TailSpec::None, (0, 256), 0);
    let mut feeder = SilentFeeder;
    render(
        &mut prep,
        &mut tr,
        &sp,
        &mut feeder,
        capture_output(
            &dest,
            Arc::new(Mutex::new(Captured::default())),
            NO_OVERWRITE,
        ),
        &Progress::new(),
        &CancellationToken::new(),
        &mut map_noop_u32(),
    )
    .unwrap();

    // Live instance untouched: its log is exactly as before the render
    // and it still processes afterwards.
    assert_eq!(live_log.lock().unwrap().len(), live_len);
    live_rt.process(64, &ctx).unwrap();
    assert!(render_log.lock().unwrap()[0].starts_with("activate:state=0"));

    // Capability gate: Unknown and Declared reject at preflight —
    // the destination must not exist and no temp may be left.
    for support in [
        OfflineRenderSupport::Unknown,
        OfflineRenderSupport::Declared,
    ] {
        let (scratch, dest) = Scratch::new("of04-rej");
        let mut prep = prepared(
            &c,
            MockDsp::new(0, 1.0, Arc::new(Mutex::new(Vec::new()))).with_support(support),
        );
        let mut tr = transport::<u32>(128);
        play_at(&mut tr, 0);
        let sp = spec(&c, (0, 256), TailSpec::None, (0, 256), 0);
        let mut feeder = SilentFeeder;
        let err = render(
            &mut prep,
            &mut tr,
            &sp,
            &mut feeder,
            capture_output(
                &dest,
                Arc::new(Mutex::new(Captured::default())),
                NO_OVERWRITE,
            ),
            &Progress::new(),
            &CancellationToken::new(),
            &mut map_noop_u32(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            RenderError::Preflight(PreflightError::OfflineUnsupported { node, support: s })
                if node == c.proc && s == support
        ));
        assert!(!dest.exists(), "no destination on preflight rejection");
        assert_eq!(scratch.leftover_temps(), 0, "staged temp cleaned");
    }
}

fn map_noop_u32() -> impl FnMut(&ScheduledEvent<u32>, u64) -> Option<NodeEvent> {
    |_, _| None
}

// ------------------------------------------------------------------
// OF-05: real WAV output reopens through an independent reader with
// matching frame count, channels, rate, and PCM content.
// ------------------------------------------------------------------

/// Verifies the sealed staged file through `open_readback` and an
/// independent symphonia decode — the readback-verification half of
/// the output contract. The bytes come from the sealed object itself
/// (never a reopened path); they are copied into a `Cursor` because
/// `open_demuxer` requires a `'static` `MediaSource`.
fn verify_wav(
    expected: Vec<Vec<f32>>,
    equal_sample: fn(f32, f32) -> bool,
    equal_layout: fn(ChannelLayout, ChannelLayout) -> bool,
) -> impl Fn(&mut SealedFile, &OutputFacts) -> Result<(), MediaError> {
    move |sealed, facts| {
        let mut bytes = Vec::new();
        {
            let mut readback = sealed
                .open_readback()
                .map_err(|e| MediaError::with_source(ErrorKind::Io, e))?;
            readback
                .read_to_end(&mut bytes)
                .map_err(|e| MediaError::with_source(ErrorKind::Io, e))?;
        }
        let mut demuxer = ruviform_io_symphonia::open_demuxer(Cursor::new(bytes))?;
        let stream = {
            let streams = demuxer.streams();
            if streams.len() != 1 {
                return Err(MediaError::from_kind(ErrorKind::InvalidData));
            }
            streams[0].clone()
        };
        let CodecFormat::Audio(af) = &stream.codec.format else {
            return Err(MediaError::from_kind(ErrorKind::InvalidData));
        };
        if af.sample_rate != facts.sample_rate || !equal_layout(af.layout, facts.layout) {
            return Err(MediaError::from_kind(ErrorKind::InvalidData));
        }
        let mut decoder = demuxer
            .make_decoder(stream.stream.id)
            .map_err(|e| MediaError::with_source(ErrorKind::InvalidData, e))?;
        let mut planes: Vec<Vec<f32>> = Vec::new();
        let mut frames = 0u64;
        let mut take = |frame: &Frame| {
            if let Frame::Audio(audio) = frame {
                let buffer = audio.buffer();
                if planes.is_empty() {
                    planes = vec![Vec::new(); buffer.channels()];
                }
                for (c, plane) in planes.iter_mut().enumerate() {
                    plane.extend_from_slice(buffer.channel(c).unwrap());
                }
                frames += buffer.frames() as u64;
            }
        };
        while let Some(packet) = demuxer.read_packet()? {
            decoder.send_packet(packet)?;
            while let Some(frame) = decoder.receive_frame()? {
                take(&frame);
            }
        }
        decoder.drain()?;
        while let Some(frame) = decoder.receive_frame()? {
            take(&frame);
        }
        if frames != facts.frames_emitted || planes.len() != expected.len() {
            return Err(MediaError::from_kind(ErrorKind::InvalidData));
        }
        // PCM content must match the analytic prediction.
        for (plane, oracle) in planes.iter().zip(&expected) {
            if plane.len() != oracle.len()
                || !plane.iter().zip(oracle).all(|(&v, &e)| equal_sample(v, e))
            {
                return Err(MediaError::from_kind(ErrorKind::InvalidData));
            }
        }
        Ok(())
    }
}

#[test]
fn of05_wav_reopen_verify() {
    let c = chain();
    let len = 480usize;
    let input = signal(2, len);
    // Analytic one-pole prediction of the rendered PCM.
    let expected: Vec<Vec<f32>> = input
        .iter()
        .map(|plane| {
            let mut state = 0.0f32;
            plane
                .iter()
                .map(|&x| {
                    state = state * 0.5 + x;
                    state
                })
                .collect()
        })
        .collect();

    let wire = WavOutputSpec {
        sample_rate: rate(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    };
    let info = wire.stream_info();
    let info_mux = info.clone();

    let (_scratch, dest) = Scratch::new("of05");
    let mut p = prepared(&c, OnePole::new(0));
    let mut t = transport::<u32>(128);
    play_at(&mut t, 0);
    let sp = spec(&c, (0, len as u64), TailSpec::None, (0, len as u64), 0);
    let mut feeder = SignalFeeder { data: input };
    let verify = verify_wav(expected, |v, e| (v - e).abs() <= 1e-6, |v, e| v == e);

    let receipt = render(
        &mut p,
        &mut t,
        &sp,
        &mut feeder,
        RenderOutput {
            staged: StagedFile::create(&dest).unwrap(),
            make_muxer: wav_muxer_ctor(info_mux),
            encoder: Box::new(ruviform_io_wav::make_encoder(&info).expect("wav encoder")),
            publish_options: NO_OVERWRITE,
            verify: Some(verify),
            publish: SealedFile::publish,
        },
        &Progress::new(),
        &CancellationToken::new(),
        &mut map_noop_u32(),
    )
    .expect("wav render");
    assert_eq!(receipt.frames_emitted, len as u64);
    assert!(dest.exists(), "published destination exists");
    // Publish evidence: full durability was requested and achieved,
    // the staged temp is gone.
    assert_eq!(
        receipt.publish.durability(),
        DurabilityEvidence::FileAndDirectorySynced
    );
    assert_eq!(receipt.publish.temp_state(), TempState::Absent);
}

// ------------------------------------------------------------------
// OF-06: injected failures — cancel, write/disk-full, flush,
// publish, destination-exists, verify — all typed, all atomic.
// ------------------------------------------------------------------

/// Drives one standard 128-block render for failure injection:
/// `OnePole`, `Play` at 0, range = job = `[0, len)`.
fn run_render<Mk, V, Pb>(
    c: &Chain,
    len: u64,
    feeder: &mut impl InputFeeder,
    output: RenderOutput<Mk, V, Pb>,
    cancel: &CancellationToken,
) -> Result<RenderReceipt, RenderError>
where
    Mk: for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>,
    V: FnOnce(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>,
    Pb: FnOnce(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>,
{
    let mut prep = prepared(c, OnePole::new(0));
    let mut tr = transport::<u32>(128);
    play_at(&mut tr, 0);
    let sp = spec(c, (0, len), TailSpec::None, (0, len), 0);
    render(
        &mut prep,
        &mut tr,
        &sp,
        feeder,
        output,
        &Progress::new(),
        cancel,
        &mut map_noop_u32(),
    )
}

/// `RenderOutput` writing through `FailSink` — injected disk-full at
/// `budget` bytes and/or unconditional flush failure.
#[expect(
    clippy::type_complexity,
    reason = "the capturing muxer ctor is opaque by construction"
)]
fn fail_output(
    dest: &Path,
    info_mux: StreamInfo,
    budget: u64,
    fail_flush: bool,
) -> RenderOutput<
    impl for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>,
    VerifyFn,
    PublishFn,
> {
    RenderOutput {
        staged: StagedFile::create(dest).unwrap(),
        make_muxer: fail_muxer_ctor(info_mux, budget, fail_flush),
        encoder: Box::new(ruviform_io_wav::make_encoder(&wire_spec()).expect("enc")),
        publish_options: NO_OVERWRITE,
        verify: None,
        publish: SealedFile::publish,
    }
}

fn wire_spec() -> StreamInfo {
    WavOutputSpec {
        sample_rate: rate(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
    .stream_info()
}

/// `open_muxer` over the staged borrow as a named `fn` — a declared
/// `<'a>` signature generalizes where a closure's `as _` cast would
/// collapse the muxer to `Box<dyn Muxer + 'static>`.
fn wav_muxer<'a>(
    staged: &'a mut StagedFile,
    info: &StreamInfo,
) -> Result<Box<dyn Muxer + 'a>, MediaError> {
    ruviform_io_wav::open_muxer(staged, std::slice::from_ref(info)).map(|m| Box::new(m) as _)
}

/// `wav_muxer` behind an HRTB-annotated constructor — the `impl
/// for<'a> FnOnce` return type propagates the expected signature into
/// the closure, which plain closures cannot express on their own.
fn wav_muxer_ctor(
    info: StreamInfo,
) -> impl for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError> {
    move |staged: &mut StagedFile| wav_muxer(staged, &info)
}

/// `FailSink` variant of [`wav_muxer`] — same lifetime reasoning.
fn fail_muxer<'a>(
    staged: &'a mut StagedFile,
    info: &StreamInfo,
    budget: u64,
    fail_flush: bool,
) -> Result<Box<dyn Muxer + 'a>, MediaError> {
    ruviform_io_wav::open_muxer(
        FailSink {
            inner: staged,
            written: 0,
            budget,
            fail_flush,
        },
        std::slice::from_ref(info),
    )
    .map(|m| Box::new(m) as _)
}

fn fail_muxer_ctor(
    info: StreamInfo,
    budget: u64,
    fail_flush: bool,
) -> impl for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError> {
    move |staged: &mut StagedFile| fail_muxer(staged, &info, budget, fail_flush)
}

/// `RenderOutput` over `CaptureEncoder`/`NullMuxer` with caller-chosen
/// options/verify/publish hooks — the "raw" counterpart of
/// `capture_output`. `Pb` is generic so failure-injecting closures
/// (which cannot coerce to the `PublishFn` pointer) fit too.
fn raw_output<Pb>(
    dest: &Path,
    options: PublishOptions,
    verify: Option<VerifyFn>,
    publish: Pb,
) -> RenderOutput<MuxerCtor, VerifyFn, Pb>
where
    Pb: FnOnce(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>,
{
    RenderOutput {
        staged: StagedFile::create(dest).unwrap(),
        make_muxer: null_muxer,
        encoder: Box::new(CaptureEncoder {
            out: Arc::new(Mutex::new(Captured::default())),
        }),
        publish_options: options,
        verify,
        publish,
    }
}

fn assert_no_output(scratch: &Scratch, dest: &Path) {
    assert!(!dest.exists());
    assert_eq!(scratch.leftover_temps(), 0);
}

#[test]
fn of06_failure_injection() {
    let c = chain();
    let feeder_signal = || SignalFeeder {
        data: signal(2, 1_024),
    };
    let len = 512u64;
    let fresh = CancellationToken::new();

    // (a) Pre-cancelled token → Cancelled{process}, nothing emitted.
    {
        let (scratch, dest) = Scratch::new("of06-cancel");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            capture_output(
                &dest,
                Arc::new(Mutex::new(Captured::default())),
                NO_OVERWRITE,
            ),
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(err, RenderError::Cancelled { phase: "process" }));
        assert_no_output(&scratch, &dest);
    }

    // (b) Sink write failure mid-stream (disk-full) → typed output
    // failure, staged temp cleaned.
    {
        let (scratch, dest) = Scratch::new("of06-write");
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            fail_output(&dest, wire_spec(), 4_096, false),
            &fresh,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                RenderError::Output { .. } | RenderError::Finalize { .. }
            ),
            "write failure surfaces as Output/Finalize, got {err:?}"
        );
        assert_no_output(&scratch, &dest);
    }

    // (c) Sink flush failure at finalize (close/sync) → typed failure.
    {
        let (scratch, dest) = Scratch::new("of06-flush");
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            fail_output(&dest, wire_spec(), u64::MAX, true),
            &fresh,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                RenderError::Finalize { .. } | RenderError::Output { .. }
            ),
            "flush failure surfaces as Finalize/Output, got {err:?}"
        );
        assert_no_output(&scratch, &dest);
    }
}

#[test]
fn of06_staging_policy() {
    let c = chain();
    let feeder_signal = || SignalFeeder {
        data: signal(2, 1_024),
    };
    let len = 512u64;
    let fresh = CancellationToken::new();

    // (d) Publish failure → Publish carrying the real PublishFailure
    // (effect NotPublished); staged temp cleaned through the recovery
    // handle, destination untouched.
    {
        let (scratch, dest) = Scratch::new("of06-pub");
        // Renaming onto an existing *directory* fails on every
        // platform — a deterministic real publish failure.
        std::fs::create_dir(&dest).unwrap();
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            raw_output(
                &dest,
                PublishOptions::new(PublishMode::Replace, Durability::FileSync),
                None,
                SealedFile::publish,
            ),
            &fresh,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                RenderError::Publish {
                    ref source,
                    ref cleanup,
                } if source.effect() == PublishEffect::NotPublished
                    && cleanup.is_none()
            ),
            "publish failure keeps NotPublished effect, got {err:?}"
        );
        assert!(dest.is_dir(), "existing directory untouched");
        assert_eq!(scratch.leftover_temps(), 0, "staged temp cleaned");
    }

    // (e) Destination exists → DestinationExists before rendering;
    // existing destination byte-for-byte untouched.
    {
        let (scratch, dest) = Scratch::new("of06-dest");
        std::fs::write(&dest, b"pre-existing").unwrap();
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            capture_output(
                &dest,
                Arc::new(Mutex::new(Captured::default())),
                NO_OVERWRITE,
            ),
            &fresh,
        )
        .unwrap_err();
        assert!(matches!(err, RenderError::DestinationExists { .. }));
        assert_eq!(std::fs::read(&dest).unwrap(), b"pre-existing");
        assert_eq!(scratch.leftover_temps(), 0);
    }

    // (f) Verify hook rejection → Verify; nothing published.
    {
        let (scratch, dest) = Scratch::new("of06-verify");
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            raw_output(
                &dest,
                NO_OVERWRITE,
                Some(|_p, _f| Err(MediaError::from_kind(ErrorKind::InvalidData))),
                SealedFile::publish,
            ),
            &fresh,
        )
        .unwrap_err();
        assert!(matches!(err, RenderError::Verify { .. }));
        assert_no_output(&scratch, &dest);
    }
}

#[test]
fn of06_publish_lifecycle() {
    let c = chain();
    let feeder_signal = || SignalFeeder {
        data: signal(2, 1_024),
    };
    let len = 512u64;
    let fresh = CancellationToken::new();

    // (g) Publish-time DestinationExists — a destination appearing
    // after the render-entry check is refused by the atomic CreateNew
    // at publish and maps to the dedicated variant. The real staged
    // temp is cleaned via the failure's recovery handle.
    {
        let (scratch, dest) = Scratch::new("of06-destpub");
        let dest_inject = dest.clone();
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            raw_output(&dest, NO_OVERWRITE, None, move |sealed, opts| {
                // Destination appears between the early check and
                // the atomic publish — a real DestinationExists
                // PublishFailure (its temp survives inside the
                // failure's recovery handle).
                std::fs::write(&dest_inject, b"snuck in").unwrap();
                sealed.publish(opts)
            }),
            &fresh,
        )
        .unwrap_err();
        assert!(
            matches!(err, RenderError::DestinationExists { .. }),
            "publish-time refusal maps to DestinationExists, got {err:?}"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"snuck in");
        assert_eq!(scratch.leftover_temps(), 0, "staged temp cleaned");
    }

    // (h) Cancel between verify and publish → Cancelled{publish};
    // the sealed temp is dropped and cleaned.
    {
        let (scratch, dest) = Scratch::new("of06-pubcancel");
        let cancel = CancellationToken::new();
        let cancel_in_verify = cancel.clone();
        let err = run_render(
            &c,
            len,
            &mut feeder_signal(),
            RenderOutput {
                staged: StagedFile::create(&dest).unwrap(),
                make_muxer: null_muxer,
                encoder: Box::new(CaptureEncoder {
                    out: Arc::new(Mutex::new(Captured::default())),
                }),
                publish_options: NO_OVERWRITE,
                verify: Some(move |_sealed: &mut SealedFile, _f: &OutputFacts| {
                    cancel_in_verify.cancel();
                    Ok(())
                }),
                publish: SealedFile::publish,
            },
            &cancel,
        )
        .unwrap_err();
        assert!(
            matches!(err, RenderError::Cancelled { phase: "publish" }),
            "cancel after verify hits the publish phase, got {err:?}"
        );
        assert_no_output(&scratch, &dest);
    }
}

#[test]
fn collect_plan_across_blocks() {
    let (_scratch, dest) = Scratch::new("collect-many");
    let c = chain();
    let mut p = prepared(&c, OnePole::new(0));
    let weak = Arc::downgrade(p.plan());
    let mut t = transport::<u32>(4);
    play_at(&mut t, 0);
    let captured = Arc::new(Mutex::new(Captured::default()));
    let progress = Progress::new();
    let receipt = render(
        &mut p,
        &mut t,
        &spec(&c, (0, 64), TailSpec::None, (0, 64), 64),
        &mut SignalFeeder {
            data: vec![vec![1.]; 2],
        },
        capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
        &progress,
        &CancellationToken::new(),
        &mut no_events,
    )
    .unwrap();
    assert_eq!(
        (
            receipt.blocks_processed,
            receipt.frames_emitted,
            progress.completed()
        ),
        (16, 64, 64)
    );
    let out = captured.lock().unwrap();
    assert_eq!(out.runs, (0..16).map(|i| (i * 4, 4)).collect::<Vec<_>>());
    let expected = (0..64).map(|i| 0.5f32.powi(i)).collect::<Vec<_>>();
    assert_eq!(out.planes, vec![expected; 2]);
    drop(p);
    assert!(weak.upgrade().is_none());
}

#[test]
fn collect_plan_many_inputs() {
    use common::{conn, node, port, pref, stereo};
    use ruviform_graph::{Direction, GraphBuilder, NodeKind, PortRole};
    let mut b = GraphBuilder::new();
    let (sink, inputs) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    for _ in 0..5 {
        let (src, outputs) = b.add_node(&node(
            NodeKind::Source,
            vec![port(Direction::Output, PortRole::Main, stereo())],
        ));
        b.connect(&conn(pref(src, outputs[0]), pref(sink, inputs[0])));
    }
    let mut p = PreparedRender::compile(
        &validate(&b.build()),
        &mut MockFactory::default(),
        config(4),
        8,
        8,
    )
    .unwrap();
    assert_eq!(p.plan().inputs.len(), 5);
    let weak = Arc::downgrade(p.plan());
    let mut t = transport::<u32>(4);
    play_at(&mut t, 0);
    let captured = Arc::new(Mutex::new(Captured::default()));
    let (_scratch, dest) = Scratch::new("collect-five");
    let sp = RenderSpec {
        output_port: inputs[0],
        ..spec(&chain(), (0, 4), TailSpec::None, (0, 4), 4)
    };
    render(
        &mut p,
        &mut t,
        &sp,
        &mut SignalFeeder {
            data: vec![vec![0.125; 4]; 2],
        },
        capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
        &Progress::new(),
        &CancellationToken::new(),
        &mut no_events,
    )
    .unwrap();
    assert_eq!(captured.lock().unwrap().planes, vec![vec![0.625; 4]; 2]);
    drop(p);
    assert!(weak.upgrade().is_none());
}

#[test]
fn collect_plan_on_abort() {
    let c = chain();
    for cancel_early in [true, false] {
        let (scratch, dest) = Scratch::new("collect-abort");
        let mut p = prepared(&c, OnePole::new(0));
        let weak = Arc::downgrade(p.plan());
        let mut t = transport::<u32>(if cancel_early { 4 } else { 128 });
        play_at(&mut t, 0);
        let cancel = CancellationToken::new();
        let mut progress = Progress::new();
        if cancel_early {
            let token = cancel.clone();
            progress.set_listener(move |n, _| {
                if n == 8 {
                    token.cancel();
                }
            });
        }
        let output = fail_output(&dest, wire_spec(), u64::MAX, true);
        let err = render(
            &mut p,
            &mut t,
            &spec(&c, (0, 512), TailSpec::None, (0, 512), 512),
            &mut SignalFeeder {
                data: signal(2, 512),
            },
            output,
            &progress,
            &cancel,
            &mut no_events,
        )
        .unwrap_err();
        if cancel_early {
            assert!(matches!(err, RenderError::Cancelled { phase: "process" }));
            assert_eq!(progress.completed(), 8);
        } else {
            assert!(matches!(
                err,
                RenderError::Output { .. } | RenderError::Finalize { .. }
            ));
        }
        assert_no_output(&scratch, &dest);
        drop(p);
        assert!(weak.upgrade().is_none());
    }
}

#[test]
fn offline_matrix_matches_realtime_oracle() {
    use ruviform_audio::typed::{ChannelMatrixProcessor, MatrixBudget, MatrixRow, Tap};
    // Scope the offline attestation to this fixture, not all caller matrices.
    struct Tested(ChannelMatrixProcessor);
    impl GraphProcessor for Tested {
        fn io_geometry(&self) -> ruviform_audio::typed::ProcessorIoGeometry {
            self.0.io_geometry()
        }
        fn offline_support(&self) -> OfflineRenderSupport {
            OfflineRenderSupport::Verified
        }
        fn process(&mut self, io: &mut NodeIo<'_>, ctx: &RtContext) {
            self.0.process(io, ctx);
        }
    }
    let format = common::fmt(48_000, ChannelLayout::Stereo);
    let rows = [0.5, -0.5]
        .map(|gain| MatrixRow::Sum(vec![Tap { src: 0, gain: 0.5 }, Tap { src: 1, gain }]));
    let matrix = ChannelMatrixProcessor::prepare(
        format,
        format,
        &rows,
        MatrixBudget {
            max_frames: 768,
            max_inputs: 2,
            max_outputs: 2,
            max_taps: 4,
            max_macs_per_block: 3072,
        },
    )
    .unwrap();
    assert_eq!(matrix.offline_support(), OfflineRenderSupport::Unknown);
    let c = chain();
    let mut p = prepared(&c, Tested(matrix));
    let mut t = transport::<u32>(2);
    play_at(&mut t, 0);
    let (_scratch, dest) = Scratch::new("matrix");
    let captured = Arc::new(Mutex::new(Captured::default()));
    render(
        &mut p,
        &mut t,
        &spec(&c, (0, 3), TailSpec::None, (0, 3), 3),
        &mut SignalFeeder {
            data: vec![vec![1., 0., 1.], vec![0., 1., -1.]],
        },
        capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
        &Progress::new(),
        &CancellationToken::new(),
        &mut no_events,
    )
    .unwrap();
    assert_eq!(
        captured.lock().unwrap().planes,
        vec![vec![0.5, 0.5, 0.], vec![0.5, -0.5, 1.]]
    );
}

fn check_one_pole_oracle(planes: &[Vec<f32>]) {
    let expected = [
        1f32,
        0.5,
        0.25,
        0.125,
        0.0625,
        0.03125,
        0.015_625,
        0.007_812_5,
    ];
    assert_eq!(planes.len(), 2);
    for (plane, scale) in planes.iter().zip([1., -0.5]) {
        assert_eq!(plane.len(), 8);
        for (&v, want) in plane.iter().zip(expected) {
            assert_eq!(v.to_bits(), (scale * want).to_bits());
        }
    }
}

#[test]
fn sdk_stateful_lifecycle_parity() {
    use ruviform_audio::{AudioNode, Graph, GraphPlan};
    use ruviform_audio_core::AudioBufferViewMut;

    struct LegacyPole([f32; 2]);
    impl AudioNode for LegacyPole {
        fn pull(&mut self, out: &mut AudioBufferViewMut<'_, f32>, _: &RtContext) {
            for (ch, state) in self.0.iter_mut().enumerate() {
                for sample in out.channel_mut(ch).unwrap() {
                    *state = *sample + 0.5 * *state;
                    *sample = *state;
                }
            }
        }
    }

    let c = chain();
    let input = [
        [1., 0., 0., 0., 0., 0., 0., 0.],
        [-0.5, 0., 0., 0., 0., 0., 0., 0.],
    ];
    let (mut runtime, mut rt) = GraphRuntime::new(&config(4), 8, 8);
    let mut factory = MockFactory::default();
    factory.pending.insert(c.proc, Box::new(OnePole::new(0)));
    let plan = Compiler::new(config(4))
        .compile(
            &validate(&c.spec),
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            1,
        )
        .unwrap();
    runtime.publish(plan).unwrap();
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.status().snapshot().active_generation, 0);
    let mut typed = [vec![], vec![]];
    let mut start = 0;
    for frames in [3, 1, 4] {
        let end = start + frames;
        common::feed(
            &mut rt,
            c.src_out,
            &[&input[0][start..end], &input[1][start..end]],
        );
        rt.process(frames, &RtContext::mint()).unwrap();
        assert_eq!(runtime.status().snapshot().active_generation, 1);
        for (dst, src) in typed.iter_mut().zip(common::drain(&mut rt, c.sink_in)) {
            dst.extend_from_slice(&src[..frames]);
        }
        runtime.collect();
        start = end;
    }
    drop(rt);
    runtime.collect();
    let stats = runtime.status().snapshot();
    assert_eq!(stats.retire_overflows, 0);
    assert_eq!(stats.plan_retire_overflows, 0);
    assert_eq!(stats.fault_flags, 0);
    check_one_pole_oracle(&typed);

    let (_scratch, dest) = Scratch::new("lifecycle");
    let mut offline = prepared(&c, OnePole::new(0));
    let mut timeline = transport::<u32>(5);
    play_at(&mut timeline, 0);
    let progress = Progress::new();
    let captured = Arc::new(Mutex::new(Captured::default()));
    let receipt = render(
        &mut offline,
        &mut timeline,
        &spec(&c, (0, 8), TailSpec::None, (0, 8), 5),
        &mut SignalFeeder {
            data: input.iter().map(|p| p.to_vec()).collect(),
        },
        capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
        &progress,
        &CancellationToken::new(),
        &mut no_events,
    )
    .unwrap();
    assert_eq!(receipt.frames_emitted, 8);
    assert_eq!(progress.completed(), 8);
    let saved = captured.lock().unwrap();
    assert_eq!(saved.runs, [(0, 5), (5, 3)]);
    check_one_pole_oracle(&saved.planes);
    drop(saved);

    let mut graph = Graph::new();
    graph.push(Box::new(LegacyPole([0.; 2])));
    let plan = GraphPlan::new(graph);
    let mut legacy = [vec![], vec![]];
    for offset in [0, 4] {
        let mut buf = [0.; 8];
        for ch in 0..2 {
            buf[ch * 4..(ch + 1) * 4].copy_from_slice(&input[ch][offset..offset + 4]);
        }
        plan.drive(
            &mut AudioBufferViewMut::try_new(&mut buf, 2, 4).unwrap(),
            &RtContext::mint(),
        );
        for ch in 0..2 {
            legacy[ch].extend_from_slice(&buf[ch * 4..(ch + 1) * 4]);
        }
    }
    check_one_pole_oracle(&legacy);
}

mod aligned_taps {
    use super::*;
    use common::{conn, fmt, node, port, pref};
    use ruviform_audio::render::{TapRenderSpec, TapSink, TapSpec, TapView, render_taps};
    use ruviform_graph::{Direction, GraphBuilder, NodeKind, PortFormat, PortRole};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RealDelay {
        history: Vec<f32>,
        delay: u32,
        cursor: usize,
        calls: Arc<AtomicUsize>,
    }
    impl RealDelay {
        fn new(delay: u32, calls: Arc<AtomicUsize>) -> Self {
            Self {
                history: vec![0.; delay as usize * 2],
                delay,
                cursor: 0,
                calls,
            }
        }
    }
    impl GraphProcessor for RealDelay {
        fn latency(&self) -> u32 {
            self.delay
        }
        fn offline_support(&self) -> OfflineRenderSupport {
            OfflineRenderSupport::Verified
        }
        fn process(&mut self, io: &mut NodeIo<'_>, _: &RtContext) {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let input = io.input(0).unwrap();
            let mut output = io.output(0).unwrap();
            let delay = self.delay as usize;
            for ch in 0..output.channels() {
                let source = input.channel(ch).unwrap();
                for (i, x) in output.channel_mut(ch).unwrap().iter_mut().enumerate() {
                    *x = if delay == 0 {
                        source[i]
                    } else {
                        let slot = ch * delay + (self.cursor + i) % delay;
                        std::mem::replace(&mut self.history[slot], source[i])
                    };
                }
            }
            if delay > 0 {
                self.cursor = (self.cursor + input.channel(0).unwrap().len()) % delay;
            }
        }
    }

    fn branches(delays: &[u32]) -> (PreparedRender, Vec<TapSpec>, Arc<AtomicUsize>) {
        let mut builder = GraphBuilder::new();
        let mut factory = MockFactory::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut taps = vec![];
        for (i, &delay) in delays.iter().enumerate() {
            let layout = if i % 2 == 0 {
                ChannelLayout::Mono
            } else {
                ChannelLayout::Stereo
            };
            let format = PortFormat::Audio(fmt(48000, layout));
            let input = || port(Direction::Input, PortRole::Main, format);
            let output = || port(Direction::Output, PortRole::Main, format);
            let (src, from) = builder.add_node(&node(NodeKind::Source, vec![output()]));
            let (proc, middle) =
                builder.add_node(&node(NodeKind::Processor, vec![input(), output()]));
            let (sink, to) = builder.add_node(&node(NodeKind::Sink, vec![input()]));
            builder.connect(&conn(pref(src, from[0]), pref(proc, middle[0])));
            builder.connect(&conn(pref(proc, middle[1]), pref(sink, to[0])));
            factory
                .pending
                .insert(proc, Box::new(RealDelay::new(delay, Arc::clone(&calls))));
            taps.push(TapSpec {
                port: to[0],
                layout,
            });
        }
        let graph = PreparedRender::compile(
            &validate(&builder.build()),
            &mut factory,
            config(257),
            16,
            8,
        )
        .unwrap();
        (graph, taps, calls)
    }

    #[derive(Default)]
    struct Groups {
        runs: Vec<(i64, usize)>,
        planes: Vec<Vec<f32>>,
        fail: Option<usize>,
    }
    impl TapSink for Groups {
        fn write_group(
            &mut self,
            start: MediaTime,
            frames: u32,
            views: &[TapView<'_>],
        ) -> Result<(), RenderError> {
            if self.fail == Some(self.runs.len()) {
                return Err(RenderError::Process {
                    detail: "sink failure".into(),
                });
            }
            assert_eq!(start.base(), base());
            self.runs.push((start.value(), frames as usize));
            let mut plane = 0;
            for tap in views {
                let width = tap.spec.layout.channels() as usize;
                assert!(tap.channel(width).is_none());
                for channel in 0..width {
                    let samples = tap.channel(channel).unwrap();
                    assert_eq!(samples.len(), frames as usize);
                    if self.planes.len() == plane {
                        self.planes.push(vec![]);
                    }
                    self.planes[plane].extend_from_slice(samples);
                    plane += 1;
                }
            }
            Ok(())
        }
    }

    fn job(taps: &[TapSpec], block_frames: u32, max: u32) -> TapRenderSpec<'_> {
        TapRenderSpec {
            sample_rate: rate(),
            range_start: 0,
            range_end: 1000,
            tail: TailSpec::None,
            job_start: 0,
            job_end: 1000 + u64::from(max),
            block_frames,
            scratch_budget: usize::MAX,
            taps,
        }
    }
    fn pulse() -> SignalFeeder {
        let mut left = vec![0.; 1000];
        for i in [0, 123, 999] {
            left[i] = 1.;
        }
        SignalFeeder {
            data: vec![left.clone(), left.iter().map(|x| -x).collect()],
        }
    }
    #[test]
    fn twelve_partitions_match_declared_physical_delays() {
        for delays in [&[0, 7][..], &[0, 0, 7], &[5, 9, 12]] {
            for chunk in [1, 7, 64, 257] {
                let (plan, taps, calls) = branches(delays);
                let spec = job(&taps, chunk, *delays.last().unwrap());
                let mut groups = Groups::default();
                let count = render_taps(
                    plan,
                    &spec,
                    &mut pulse(),
                    &mut groups,
                    &CancellationToken::new(),
                )
                .unwrap();
                assert_eq!(count, 1000);
                assert_eq!(
                    calls.load(Ordering::Relaxed),
                    usize::try_from(spec.job_end.div_ceil(u64::from(chunk))).unwrap()
                        * delays.len()
                );
                let expected = pulse().data;
                assert_eq!(groups.planes.len(), delays.len() + 1);
                for (i, plane) in groups.planes.iter().enumerate() {
                    assert_eq!(
                        plane,
                        &expected[usize::from(i == 2)],
                        "delays={delays:?}, chunk={chunk}, plane={i}"
                    );
                }
            }
        }
    }

    #[test]
    fn subset_nonzero_range_tail_and_budget() {
        for budget in [135, 136] {
            let (plan, taps, calls) = branches(&[5, 9, 12]);
            let selected = [taps[1], taps[0]];
            let spec = TapRenderSpec {
                range_start: 122,
                tail: TailSpec::Known(5),
                job_end: 1017,
                scratch_budget: budget,
                ..job(&selected, 7, 12)
            };
            let mut groups = Groups::default();
            let result = render_taps(
                plan,
                &spec,
                &mut pulse(),
                &mut groups,
                &CancellationToken::new(),
            );
            if budget == 135 {
                assert!(result.is_err());
                assert_eq!(calls.load(Ordering::Relaxed), 0);
                continue;
            }
            assert_eq!(result.unwrap(), 883);
            assert_eq!(groups.runs[0].0, 122);
            let mut expected = pulse().data;
            for channel in &mut expected {
                channel.extend([0.; 5]);
            }
            for (plane, ch) in groups.planes.iter().zip([0, 1, 0]) {
                assert_eq!(plane, &expected[ch][122..]);
            }
        }
    }

    #[test]
    fn invalid_ports_cancel_and_sink_failure_stop_the_job() {
        for case in 0..6 {
            let (plan, mut taps, calls) = branches(&[0, 7]);
            let cancel = CancellationToken::new();
            let mut groups = Groups::default();
            match case {
                0 => taps[1] = taps[0],
                1 => taps[0].port = plan.plan().inputs[0].0,
                2 => taps[0].layout = ChannelLayout::Stereo,
                3 => cancel.cancel(),
                4 => groups.fail = Some(1),
                _ => taps.clear(),
            }
            let spec = job(&taps, 64, 7);
            let result = render_taps(plan, &spec, &mut pulse(), &mut groups, &cancel);
            assert!(result.is_err());
            assert_eq!(calls.load(Ordering::Relaxed), if case == 4 { 4 } else { 0 });
            assert_eq!(groups.runs.len(), usize::from(case == 4));
        }
    }

    #[test]
    fn single_tap_matches_existing_render_pcm_and_time() {
        let c = chain();
        let make = || prepared(&c, RealDelay::new(7, Arc::new(AtomicUsize::new(0))));
        let (_scratch, dest) = Scratch::new("tap-parity");
        let mut timeline = transport::<u32>(64);
        play_at(&mut timeline, 0);
        let captured = Arc::new(Mutex::new(Captured::default()));
        render(
            &mut make(),
            &mut timeline,
            &spec(&c, (0, 1000), TailSpec::None, (0, 1007), 64),
            &mut pulse(),
            capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
            &Progress::new(),
            &CancellationToken::new(),
            &mut no_events,
        )
        .unwrap();
        let mut groups = Groups::default();
        let ports = [TapSpec {
            port: c.sink_in,
            layout: ChannelLayout::Stereo,
        }];
        render_taps(
            make(),
            &job(&ports, 64, 7),
            &mut pulse(),
            &mut groups,
            &CancellationToken::new(),
        )
        .unwrap();
        let old = captured.lock().unwrap();
        assert_eq!(old.runs, groups.runs);
        assert_eq!(old.planes, groups.planes);
    }

    #[test]
    fn no_double_compensation_on_mixed_output() {
        let merge = common::merge();
        let mut factory = MockFactory::default();
        for (node, delay) in [(merge.a, 0), (merge.b, 7)] {
            factory.pending.insert(
                node,
                Box::new(RealDelay::new(delay, Arc::new(AtomicUsize::new(0)))),
            );
        }
        let plan = PreparedRender::compile(&validate(&merge.spec), &mut factory, config(64), 8, 8)
            .unwrap();
        let ports = [TapSpec {
            port: merge.sink_in,
            layout: ChannelLayout::Stereo,
        }];
        let mut groups = Groups::default();
        render_taps(
            plan,
            &job(&ports, 64, 7),
            &mut pulse(),
            &mut groups,
            &CancellationToken::new(),
        )
        .unwrap();
        for (plane, src) in groups.planes.iter().zip(pulse().data) {
            assert_eq!(plane.len(), 1000);
            for (&x, y) in plane.iter().zip(src) {
                assert!((x - 2. * y).abs() < 1e-7);
            }
        }
    }
}

/// Immutable matrices use the actual production processor, NOT the fixture's
/// attestation wrapper above. Each path has its own fixed PCM oracle.
#[test]
fn rt_fixed_matrix_and_sequential_exact_wav_match_independent_pcm() {
    use ruviform_audio::typed::{
        ChannelMatrixProcessor, FactoryError, InstalledInfo, MatrixBudget, MatrixRow,
        PrepareOutcome, Tap,
    };
    use ruviform_graph::{NodeKind, NodeSpec, PortFormat};

    let half = MatrixRow::Sum(vec![Tap { src: 1, gain: 0.5 }, Tap { src: 0, gain: 0.5 }]);
    let unit = MatrixRow::Sum(vec![Tap { src: 0, gain: 1.0 }]);
    let mono = common::fmt(RATE, ChannelLayout::Mono);
    let stereo = common::fmt(RATE, ChannelLayout::Stereo);
    let cases = [
        (
            stereo,
            mono,
            vec![half],
            vec![vec![1., 0., 1., 1., 0.], vec![0., 1., 1., -1., 0.]],
            vec![vec![0.5_f32, 0.5, 1., 0., 0.]],
        ),
        (
            mono,
            stereo,
            vec![unit.clone(), unit],
            vec![vec![1., 0., -1., 0.25, 0.]],
            vec![vec![1., 0., -1., 0.25, 0.]; 2],
        ),
    ];
    for (input, output, rows, pcm, expected) in cases {
        let c = common::chain_with_formats(PortFormat::Audio(input), PortFormat::Audio(output));
        let g = validate(&c.spec);
        for block in 1..=4_u32 {
            let max = usize::try_from(block).unwrap();
            let mut factory = |node: &NodeSpec, _: Option<&InstalledInfo>| {
                if node.kind() != NodeKind::Processor {
                    return Ok(PrepareOutcome::Boundary);
                }
                ChannelMatrixProcessor::prepare(
                    input,
                    output,
                    &rows,
                    MatrixBudget {
                        max_frames: max,
                        max_inputs: 2,
                        max_outputs: 2,
                        max_taps: 2,
                        max_macs_per_block: 2 * max,
                    },
                )
                .map_err(|_| FactoryError::from("invalid oracle declaration"))?
                .for_node(node)
            };
            check_fixed_matrix_rt(&c, &mut factory, max, &pcm, &expected);
            let mut exact = PreparedRender::compile(&g, &mut factory, config(max), 8, 8).unwrap();
            assert_eq!(
                exact.capabilities()[&c.proc],
                OfflineRenderSupport::Verified
            );
            exact.validate_offline_capabilities().unwrap();
            assert_eq!(exact.total_latency(), 0);
            check_fixed_matrix_wav(&c, &mut exact, output.layout, block, &pcm, &expected);
        }
    }
}

fn check_fixed_matrix_wav(
    c: &Chain,
    exact: &mut PreparedRender,
    layout: ChannelLayout,
    block: u32,
    pcm: &[Vec<f32>],
    expected: &[Vec<f32>],
) {
    let mut t = transport::<u32>(block);
    play_at(&mut t, 0);
    let sp = RenderSpec {
        layout,
        ..spec(c, (0, 5), TailSpec::None, (0, 5), block)
    };
    let wire = WavOutputSpec {
        sample_rate: rate(),
        layout,
        sample_format: SampleFormat::F32,
    }
    .stream_info();
    let (_scratch, dest) = Scratch::new("fixed-matrix");
    let receipt = render(
        exact,
        &mut t,
        &sp,
        &mut SignalFeeder { data: pcm.to_vec() },
        RenderOutput {
            staged: StagedFile::create(&dest).unwrap(),
            make_muxer: wav_muxer_ctor(wire.clone()),
            encoder: Box::new(ruviform_io_wav::make_encoder(&wire).unwrap()),
            publish_options: NO_OVERWRITE,
            verify: Some(verify_wav(
                expected.to_vec(),
                |a, b| a.to_bits() == b.to_bits(),
                |decoded, rendered| {
                    // Legacy one-channel WAV has no speaker mask. The
                    // independent reader defaults it to front left, while the
                    // graph and RenderSpec use mono (front center). Check the
                    // single wire plane without treating other masks alike.
                    decoded == rendered
                        || (rendered == ChannelLayout::Mono
                            && decoded
                                == ChannelLayout::custom(
                                    ruviform_audio_core::SpeakerMask::FRONT_LEFT,
                                )
                                .unwrap())
                },
            )),
            publish: SealedFile::publish,
        },
        &Progress::new(),
        &CancellationToken::new(),
        &mut no_events,
    )
    .unwrap();
    assert!(dest.exists());
    assert_eq!(
        (
            receipt.range_start,
            receipt.range_end_with_tail,
            receipt.frames_emitted
        ),
        (0, 5, 5)
    );
    assert_eq!(receipt.blocks_processed, 5_u64.div_ceil(u64::from(block)));
}

fn check_fixed_matrix_rt(
    c: &Chain,
    factory: &mut dyn ruviform_audio::typed::NodeFactory,
    max: usize,
    pcm: &[Vec<f32>],
    expected: &[Vec<f32>],
) {
    let g = validate(&c.spec);
    let (mut owner, mut rt) = GraphRuntime::new(&config(max), 8, 8);
    let plan = Compiler::new(config(max))
        .compile(&g, factory, owner.registry(), owner.allocator(), 1)
        .unwrap();
    assert_eq!(plan.plan.total_latency, 0);
    owner.publish(plan).unwrap();
    for start in (0..5).step_by(max) {
        let end = (start + max).min(5);
        let planes: Vec<_> = pcm.iter().map(|p| &p[start..end]).collect();
        common::feed(&mut rt, c.src_out, &planes);
        rt.process(end - start, &RtContext::mint()).unwrap();
        let actual = common::drain(&mut rt, c.sink_in);
        assert_eq!(actual.len(), expected.len());
        for (p, oracle) in actual.iter().zip(expected) {
            assert!(
                p[..end - start]
                    .iter()
                    .zip(&oracle[start..end])
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
        owner.collect();
    }
}

#[test]
fn exact_matrix_out_of_scope_rejects_before_any_pcm_or_publish() {
    use ruviform_audio::typed::{ChannelMatrixProcessor, MatrixBudget, MatrixRow, Tap};
    use ruviform_audio_core::SpeakerMask;
    use ruviform_graph::PortFormat;
    let stereo = common::fmt(RATE, ChannelLayout::Stereo);
    let mono = common::fmt(RATE, ChannelLayout::Mono);
    let slow = |layout| common::fmt(44_100, layout);
    let custom = common::fmt(
        RATE,
        ChannelLayout::custom(SpeakerMask::FRONT_LEFT).unwrap(),
    );
    let half = MatrixRow::Sum(vec![Tap { src: 0, gain: 0.5 }, Tap { src: 1, gain: 0.5 }]);
    let next_gain = MatrixRow::Sum(vec![
        Tap {
            src: 0,
            gain: 0.5_f64.next_up(),
        },
        Tap { src: 1, gain: 0.5 },
    ]);
    let scenarios = [
        (stereo, mono, vec![next_gain], 4, stereo, mono),
        (stereo, mono, vec![half.clone()], 5, stereo, mono),
        (
            slow(ChannelLayout::Stereo),
            slow(ChannelLayout::Mono),
            vec![half.clone()],
            4,
            slow(ChannelLayout::Stereo),
            slow(ChannelLayout::Mono),
        ),
        (
            stereo,
            stereo,
            vec![half.clone(), half.clone()],
            4,
            stereo,
            stereo,
        ),
        // Same channel counts, but the low-level node factory bypassed for_node.
        (
            stereo,
            mono,
            vec![half.clone()],
            4,
            slow(ChannelLayout::Stereo),
            slow(ChannelLayout::Mono),
        ),
        (stereo, mono, vec![half], 4, stereo, custom),
    ];
    for (input, output, rows, max_frames, actual_in, actual_out) in scenarios {
        let c =
            common::chain_with_formats(PortFormat::Audio(actual_in), PortFormat::Audio(actual_out));
        let mut factory = MockFactory::default();
        let matrix = ChannelMatrixProcessor::prepare(
            input,
            output,
            &rows,
            MatrixBudget {
                max_frames,
                max_inputs: 2,
                max_outputs: 2,
                max_taps: 4,
                max_macs_per_block: 4 * max_frames,
            },
        )
        .unwrap();
        factory.pending.insert(c.proc, Box::new(matrix));
        let mut exact =
            PreparedRender::compile(&validate(&c.spec), &mut factory, config(4), 8, 8).unwrap();
        let mut t = transport::<u32>(4);
        play_at(&mut t, 0);
        let (scratch, dest) = Scratch::new("uncertified-matrix");
        let captured = Arc::new(Mutex::new(Captured::default()));
        let err = render(
            &mut exact,
            &mut t,
            &RenderSpec {
                layout: actual_out.layout,
                ..spec(&c, (0, 5), TailSpec::None, (0, 5), 4)
            },
            &mut SilentFeeder,
            capture_output(&dest, Arc::clone(&captured), NO_OVERWRITE),
            &Progress::new(),
            &CancellationToken::new(),
            &mut no_events,
        )
        .unwrap_err();
        assert!(
            matches!(err,RenderError::Preflight(PreflightError::OfflineUnsupported {node,support:OfflineRenderSupport::Unknown}) if node == c.proc)
        );
        assert_eq!(captured.lock().unwrap().planes, [] as [Vec<f32>; 0]);
        assert_no_output(&scratch, &dest);
    }
}
