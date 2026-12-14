//! `feedback_cost_poc` bench — Issue #316 Slice 5 cost-model
//! measurement harness.
//!
//! Measures the unit-cost coefficients the Issue #316
//! `FeedbackResourceBudget` CPU model
//! (`max_loop_passes × |SCC member| × per-node process cost`,
//! design doc Slice-1 予算枠組み) and the bounded-scheduling ADR
//! need. The default compiler continues to reject delayed edges.
//! `process_feedback` measures one opt-in 512-frame stereo callback
//! and immediate non-RT collection, without external inputs.
//!
//! - **`process_chain`** — `chain/n{nodes}_f{frames}`: N series gain
//!   processors between one boundary input and one boundary output.
//!   The per-node slope of callback cost vs N isolates schedule +
//!   per-node process cost; the intercept carries feed + boundary +
//!   fixed overhead. Frames sweep {64,128,256,512} × nodes
//!   {1,2,4,8,16}.
//! - **`process_fanin`** — `fanin/b{branches}_f{frames}`: K parallel
//!   gain branches merged at one Sink input. Each added branch adds
//!   BOTH a gain processor node AND a merge edge binding (scratch
//!   materialization), so the branch-count slope is the *total*
//!   marginal cost per branch — the merge-specific share is the
//!   slope minus the same-frames `process_chain` node marginal.
//!   Branches {2,4,8} × frames {128,512}.
//! - **`process_pdc_edge`** — `pdc_edge/d{delay}`: the two-branch
//!   merge where the slow branch declares `delay` frames of own
//!   latency, so the PDC pass installs one `delay`-deep
//!   [`DelayLine`] ring on the fast branch's merge edge. `d0` is
//!   the no-ring baseline (equal latencies). Delays
//!   {0,64,256,1024,4096,16384} at 512 frames — the in-situ ring
//!   cost inside a real `RtRuntime::process` schedule.
//! - **`delayline_ring`** — `ring/d{delay}_f{frames}`: raw
//!   [`DelayLine::process_add`] traffic — one stereo edge's ring
//!   read+add+write per iteration (both channels). Delays
//!   {1,64,512,4096,16384,65536} × frames {64,512}. This bounds the
//!   *bandwidth* term a feedback ring would pay; pass/segment
//!   policy overhead is a scheduling-slice decision, not measured
//!   here.
//! - **`validate`** — `dag/legacy_n{n}` (frozen M1 [`Validator`])
//!   and `dag/feedback_n{n}` / `scc/feedback_k{k}`
//!   ([`FeedbackValidator`]) — compile-side structural cost vs node
//!   count on DAGs and vs SCC size on admissible feedback cycles.
//! - **`assess`** — `loop/k{k}`: [`LoopAssessor::assess`] over a
//!   validated k-member feedback cycle with all-`Stable` declared
//!   contracts — the per-SCC analysis cost (contract collection,
//!   gain composition, budget checks) vs SCC size.
//!
//! ## Timed unit and throughput
//!
//! Each DAG `process_*` bench times **one full callback** — the
//! `drive_callback` helper's pattern refill + boundary feed +
//! `RtRuntime::process` — batched `K` callbacks per iteration so
//! each iteration moves ~`SAMPLES_PER_ITER` f32 samples. Criterion
//! reports `thrpt` as a *rate* in elements per second (Melem/s in
//! the evidence log) — ns per channel-sample is its inverse
//! (`1e9 / thrpt`), equivalently median iteration time /
//! `SAMPLES_PER_ITER`; per-callback cost is median iteration time /
//! callbacks-per-iteration (`iter_time × frames × channels /
//! SAMPLES_PER_ITER`), and the per-node marginal cost is the slope
//! across the N sweep. `delayline_ring` reports ns per ring sample
//! (one channel's `process_add`; a stereo edge is two calls).
//! `validate`/`assess` report ns per analysis call (iteration time /
//! `ANALYSES_PER_ITER`).
//!
//! Fixtures are built and published **once per benchmark** outside
//! the timed window; runtime state evolves across iterations
//! (callback `seq` advances) which is the honest steady-state —
//! the gain DSP is stateless so no warm-up transient exists beyond
//! the PDC ring's deterministic zero fill (warmed by construction:
//! `DelayLine::configure` clears the ring, and `d{delay}` fixtures
//! run far more ring-fills than `delay` samples before measurement
//! stabilizes — criterion warm-up covers it).
//!
//! - **time budget**: reduced `warm_up_time` / `measurement_time` /
//!   `sample_size` on every group, same budget shape as
//!   `ruviform-rt`'s `rt_observability_poc`.
//! - **filter**: `cargo bench -p ruviform-audio -- <filter>` (e.g.
//!   `chain`, `fanin`, `pdc`, `ring`, `validate`, `assess`) selects
//!   matching benchmarks — the quick-run convention.
//!
//! Run-start environment metadata (OS / CPU model / core count /
//! rustc / criterion / target crate version) is printed to stdout
//! exactly once, for transcription into the experiment log.

use std::hint::black_box;
use std::sync::Once;
use std::time::Duration;

use criterion::{
    BenchmarkGroup, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main,
    measurement::WallTime,
};
use ruviform_audio::typed::feedback_cost_poc::{
    GainFactory, activate, chain_spec, drive_callback, dsp_feedback_capabilities, fanin_spec,
    feed_scratch, feedback_cycle_spec, generous_budget, merge_pair_spec, verified_contract,
};
use ruviform_audio::typed::{CompilerConfig, DEFAULT_ALIGNMENT, DelayLine, LoopAssessor};
use ruviform_graph::{FeedbackValidator, Validator};
use ruviform_rt::RtContext;

/// Stereo f32 samples moved per timed iteration of the `process_*`
/// groups — `K = SAMPLES_PER_ITER / (frames × channels)` callbacks.
const SAMPLES_PER_ITER: usize = 8192;

/// Channels every fixture presents (stereo boundary ports).
const CHANNELS: usize = 2;

/// Callback frame bound — covers the largest `frames` sweep point.
const MAX_FRAMES: usize = 512;

/// PDC headroom — must exceed the largest swept own-latency (16384).
const MAX_DELAY_FRAMES: u32 = 32 * 1024;

/// Analysis calls per timed iteration of the `validate`/`assess`
/// groups — compile-side work is µs-scale, so a fixed batch keeps
/// every iteration above criterion's resolution floor.
const ANALYSES_PER_ITER: usize = 64;

/// Feedback-cycle explicit quanta for the SCC fixtures — at the
/// scheduling quantum (`max_frames`) so the closing edge passes the
/// block-quantized gate and every swept SCC lands on the all-pass
/// `Stable` assessment path this bench measures.
const CYCLE_QUANTA: u64 = MAX_FRAMES as u64;

/// Loop-assessment gain — deep inside the stable region so every
/// swept SCC size lands on `Stable` (the all-pass path cost).
const LOOP_GAIN: f32 = 0.5;

/// Compiler bounds covering every fixture: 16 processors max, 4
/// delay lines, stereo slots, 512-frame callbacks, 32k-frame PDC
/// headroom.
fn poc_config() -> CompilerConfig {
    CompilerConfig {
        max_frames: MAX_FRAMES,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 64,
        max_channels: CHANNELS,
        max_delay_lines: 4,
        max_delay_frames: MAX_DELAY_FRAMES,
        max_processors: 16,
    }
}

/// Creates the per-group `BenchmarkGroup` with the reduced `PoC`
/// time budget — same shape as `ruviform-rt`'s `rt_observability_poc`
/// harness.
fn poc_group<'a>(c: &'a mut Criterion, name: &str) -> BenchmarkGroup<'a, WallTime> {
    let mut group = c.benchmark_group(name);
    group
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(1))
        .sample_size(20);
    group
}

/// Prints the run-start environment block to stdout exactly once; the
/// experiment log transcribes it.
fn print_env_metadata() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        println!("=== feedback_cost_poc bench environment ===");
        println!("os: {} {}", std::env::consts::OS, std::env::consts::ARCH);
        println!("cpu: {}", cpu_model());
        println!("cores: {}", core_count());
        println!("rustc: {}", rustc_version());
        println!("criterion: {}", criterion_version());
        println!("ruviform-audio: {}", env!("CARGO_PKG_VERSION"));
    });
}

/// CPU model name for the environment block (brand string when available).
#[cfg(target_os = "windows")]
fn cpu_model() -> String {
    // `HKLM\...\CentralProcessor\0\ProcessorNameString` holds the brand
    // string ("Intel(R) Core(TM) …"); `reg` is a system tool on Windows.
    if let Ok(out) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "/v",
            "ProcessorNameString",
        ])
        .output()
    {
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if line.contains("ProcessorNameString")
                && let Some((_, name)) = line.split_once("REG_SZ")
            {
                return name.trim().to_string();
            }
        }
    }
    // Fallback: family/model/stepping, not the marketing name.
    std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "unknown".to_string())
}

/// CPU model name for the environment block — `/proc/cpuinfo` `model name`.
#[cfg(target_os = "linux")]
fn cpu_model() -> String {
    if let Ok(cpuinfo) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in cpuinfo.lines() {
            if let Some((key, value)) = line.split_once(':')
                && key.trim() == "model name"
            {
                return value.trim().to_string();
            }
        }
    }
    "unknown".to_string()
}

/// CPU model name for the environment block — `sysctl` brand string.
#[cfg(target_os = "macos")]
fn cpu_model() -> String {
    if let Ok(out) = std::process::Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    "unknown".to_string()
}

/// CPU model name fallback on other targets.
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn cpu_model() -> String {
    "unknown".to_string()
}

/// Logical core count for the environment block.
fn core_count() -> String {
    std::thread::available_parallelism()
        .map_or_else(|_| "unknown".to_string(), |n| n.get().to_string())
}

/// `rustc --version` of the toolchain on `PATH` (the `mise`-pinned one
/// when run via `mise exec` / `mise run`).
fn rustc_version() -> String {
    std::process::Command::new(std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string()))
        .arg("--version")
        .output()
        .map_or_else(
            |_| "unknown".to_string(),
            |out| String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
}

/// criterion version actually linked — read from the workspace
/// `Cargo.lock` (the reproducibility anchor) rather than the
/// `Cargo.toml` requirement.
fn criterion_version() -> String {
    let lock = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let Ok(text) = std::fs::read_to_string(lock) else {
        return "unknown".to_string();
    };
    let mut found = false;
    for line in text.lines().map(str::trim) {
        if found && let Some(rest) = line.strip_prefix("version = ") {
            return rest.trim_matches('"').to_string();
        }
        found = line == "name = \"criterion\"";
    }
    "unknown".to_string()
}

/// `process_chain` group — series-gain callback cost vs node count
/// and frame count. The N-slope isolates per-node schedule+process
/// cost; the intercept carries feed + boundary + fixed overhead.
fn bench_process_chain(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "process_chain");
    group.throughput(Throughput::Elements(SAMPLES_PER_ITER as u64));
    for nodes in [1usize, 2, 4, 8, 16] {
        for frames in [64usize, 128, 256, 512] {
            let callbacks = SAMPLES_PER_ITER / (frames * CHANNELS);
            group.bench_function(
                BenchmarkId::new("chain", format!("n{nodes}_f{frames}")),
                |b| {
                    let (spec, ports) = chain_spec(nodes);
                    let graph = Validator::validate(&spec).expect("chain validates");
                    let mut factory = GainFactory::new(0.5);
                    let (_runtime, mut rt) = activate(&graph, &mut factory, &poc_config());
                    let mut scratch = feed_scratch(1, CHANNELS, MAX_FRAMES);
                    let ctx = RtContext::mint();
                    let inputs = [ports.input];
                    b.iter(|| {
                        for _ in 0..callbacks {
                            drive_callback(&mut rt, &inputs, &mut scratch, frames, &ctx)
                                .expect("callback");
                        }
                    });
                },
            );
        }
    }
    group.finish();
}

/// `process_fanin` group — total marginal cost per added branch
/// (one gain node + one merge edge) vs branch count and frame
/// count; the merge-only share is derived by subtracting the
/// same-frames `process_chain` node slope.
fn bench_process_fanin(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "process_fanin");
    group.throughput(Throughput::Elements(SAMPLES_PER_ITER as u64));
    for branches in [2usize, 4, 8] {
        for frames in [128usize, 512] {
            let callbacks = SAMPLES_PER_ITER / (frames * CHANNELS);
            group.bench_function(
                BenchmarkId::new("fanin", format!("b{branches}_f{frames}")),
                |b| {
                    let (spec, ports) = fanin_spec(branches);
                    let graph = Validator::validate(&spec).expect("fanin validates");
                    let mut factory = GainFactory::new(0.5);
                    let (_runtime, mut rt) = activate(&graph, &mut factory, &poc_config());
                    let mut scratch = feed_scratch(1, CHANNELS, MAX_FRAMES);
                    let ctx = RtContext::mint();
                    let inputs = [ports.input];
                    b.iter(|| {
                        for _ in 0..callbacks {
                            drive_callback(&mut rt, &inputs, &mut scratch, frames, &ctx)
                                .expect("callback");
                        }
                    });
                },
            );
        }
    }
    group.finish();
}

/// `process_pdc_edge` group — in-situ PDC ring cost: the slow branch
/// declares `delay` frames of own latency so the merge-point PDC
/// pass installs one `delay`-deep ring on the fast branch's edge.
/// `d0` is the no-ring baseline. Fixed 512-frame callbacks.
fn bench_process_pdc_edge(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "process_pdc_edge");
    group.throughput(Throughput::Elements(SAMPLES_PER_ITER as u64));
    let frames = 512usize;
    let callbacks = SAMPLES_PER_ITER / (frames * CHANNELS);
    for delay in [0u32, 64, 256, 1024, 4096, 16384] {
        group.bench_function(BenchmarkId::new("pdc_edge", format!("d{delay}")), |b| {
            let fixture = merge_pair_spec();
            let mut factory = GainFactory::new(0.5).with_node_latency(fixture.slow_branch, delay);
            let graph = Validator::validate(&fixture.spec).expect("merge pair validates");
            let (_runtime, mut rt) = activate(&graph, &mut factory, &poc_config());
            let mut scratch = feed_scratch(1, CHANNELS, MAX_FRAMES);
            let ctx = RtContext::mint();
            let inputs = [fixture.ports.input];
            b.iter(|| {
                for _ in 0..callbacks {
                    drive_callback(&mut rt, &inputs, &mut scratch, frames, &ctx).expect("callback");
                }
            });
        });
    }
    group.finish();
}

/// `delayline_ring` group — raw [`DelayLine::process_add`] traffic:
/// one stereo edge (both channels) per iteration batch. `dst`
/// accumulates across the whole run — values stay far from overflow
/// (bounded ±1 inputs, random-walk growth) and the add cost is
/// value-independent.
fn bench_delayline_ring(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "delayline_ring");
    group.throughput(Throughput::Elements(SAMPLES_PER_ITER as u64));
    for delay in [1usize, 64, 512, 4096, 16384, 65536] {
        for frames in [64usize, 512] {
            // One "edge callback" = both channels × `frames` samples.
            let edge_callbacks = SAMPLES_PER_ITER / (frames * CHANNELS);
            group.bench_function(
                BenchmarkId::new("ring", format!("d{delay}_f{frames}")),
                |b| {
                    let mut line = DelayLine::new(CHANNELS, delay + MAX_FRAMES, DEFAULT_ALIGNMENT);
                    line.configure(u16::try_from(CHANNELS).expect("stereo fits u16"), delay);
                    // Alternating ±1 keeps `dst`'s accumulation bounded
                    // while exercising real read+add+write traffic.
                    let src: Vec<f32> = (0..frames)
                        .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
                        .collect();
                    let mut dst = vec![0.0f32; frames];
                    b.iter(|| {
                        for _ in 0..edge_callbacks {
                            for ch in 0..CHANNELS {
                                line.process_add(
                                    ch,
                                    black_box(&src[..]),
                                    black_box(&mut dst[..]),
                                    frames,
                                );
                            }
                        }
                    });
                },
            );
        }
    }
    group.finish();
}

/// `validate` group — compile-side structural cost: the frozen M1
/// [`Validator`] and the Issue #316 [`FeedbackValidator`] on the
/// same DAGs, plus `FeedbackValidator` on admissible feedback SCCs.
fn bench_validate(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "validate");
    group.throughput(Throughput::Elements(ANALYSES_PER_ITER as u64));

    for nodes in [8usize, 32, 128] {
        let (spec, _ports) = chain_spec(nodes);
        group.bench_function(BenchmarkId::new("dag", format!("legacy_n{nodes}")), |b| {
            b.iter(|| {
                for _ in 0..ANALYSES_PER_ITER {
                    let _ = black_box(Validator::validate(black_box(&spec)));
                }
            });
        });
        let validator = FeedbackValidator::new(dsp_feedback_capabilities());
        group.bench_function(BenchmarkId::new("dag", format!("feedback_n{nodes}")), |b| {
            b.iter(|| {
                for _ in 0..ANALYSES_PER_ITER {
                    let _ = black_box(validator.validate(black_box(&spec)));
                }
            });
        });
    }

    for members in [2usize, 4, 8, 16, 32] {
        let spec = feedback_cycle_spec(members, CYCLE_QUANTA);
        let validator = FeedbackValidator::new(dsp_feedback_capabilities());
        group.bench_function(
            BenchmarkId::new("scc", format!("feedback_k{members}")),
            |b| {
                b.iter(|| {
                    for _ in 0..ANALYSES_PER_ITER {
                        let _ = black_box(validator.validate(black_box(&spec)));
                    }
                });
            },
        );
    }
    group.finish();
}

/// `assess` group — [`LoopAssessor::assess`] per-SCC analysis cost
/// vs SCC size, all members on the all-`Stable` declared-contract
/// path (contract lookup + gain composition + budget checks).
fn bench_assess(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "assess");
    group.throughput(Throughput::Elements(ANALYSES_PER_ITER as u64));
    for members in [2usize, 4, 8, 16, 32] {
        let caps = dsp_feedback_capabilities();
        let spec = feedback_cycle_spec(members, CYCLE_QUANTA);
        let graph = FeedbackValidator::new(caps.clone())
            .validate(&spec)
            .expect("admissible cycle validates");
        let assessor = LoopAssessor::new(caps, generous_budget(), MAX_FRAMES as u64);
        group.bench_function(BenchmarkId::new("loop", format!("k{members}")), |b| {
            b.iter(|| {
                for _ in 0..ANALYSES_PER_ITER {
                    black_box(assessor.assess(&graph, |_| verified_contract(LOOP_GAIN)));
                }
            });
        });
    }
    group.finish();
}

fn bench_live_feedback(c: &mut Criterion) {
    use ruviform_audio::typed::{
        AudioFeedbackOptions, AudioLoopDeclaration, Compiler, GraphRuntime, LoopLatency,
    };
    use ruviform_media_core::{ClockDomainId, ClockEpochId};
    let mut group = c.benchmark_group("process_feedback");
    group.sample_size(30);
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(2));
    for members in [1, 2, 4, 8] {
        let config = poc_config();
        let (mut runtime, mut rt) = GraphRuntime::new(&config, 32, 8);
        let caps = dsp_feedback_capabilities();
        let spec = feedback_cycle_spec(members, MAX_FRAMES as u64);
        let graph = FeedbackValidator::new(caps.clone())
            .validate(&spec)
            .unwrap();
        let epoch = ClockEpochId::new(1);
        let options = AudioFeedbackOptions {
            capabilities: caps,
            budget: generous_budget(),
            max_payload_bytes: 8192,
            clock: ClockDomainId::SAMPLE_CLOCK,
            epoch,
            groups: vec![AudioLoopDeclaration {
                members: graph.feedback_sccs()[0].members.clone(),
                epoch,
                latency: LoopLatency::Declared { frames: 0 },
            }],
        };
        let compiled = Compiler::new(config)
            .compile_feedback(&graph, &mut GainFactory::new(0.5), &runtime, &options)
            .unwrap();
        runtime.publish(compiled).unwrap();
        let ctx = RtContext::mint();
        rt.process(MAX_FRAMES, &ctx).unwrap();
        runtime.collect();
        group.bench_function(format!("stereo512_k{members}"), |b| {
            b.iter(|| {
                rt.process(black_box(MAX_FRAMES), &ctx).unwrap();
                runtime.collect();
            });
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_live_feedback,
    bench_process_chain,
    bench_process_fanin,
    bench_process_pdc_edge,
    bench_delayline_ring,
    bench_validate,
    bench_assess
);
criterion_main!(benches);
