//! Audio-rate control delivery `PoC` benchmark harness (Issue #318).
//!
//! Measures the Issue's candidate wire representations of the
//! `ControlStreamSegment` contract — **Param Ramp** / **Event
//! Chunks** / **Per-sample Buffer** (`f64` and `f32` wire) plus the
//! **Declared-precision segment-law** offline mode (SCN-D) — over the
//! declared scenario set, timing both phases per method:
//!
//! - `produce` — consumer (non-RT plan-build) side: descriptor /
//!   event / dense-value generation for one block.
//! - `consume` — plugin (RT-callback) side: per-sample evaluation /
//!   hold / copy into the applied-value window.
//!
//! Scenarios (design doc scenario table): **SCN-A**
//! `RF_TEST_48K_512` (48 kHz / 512-frame / 4 streams), **SCN-B**
//! `RF_TEST_48K_128` (48 kHz / 128-frame / 2 streams — small-block
//! fixed-cost probe) and **SCN-C** `RF_TEST_48K_512_S16` (48 kHz /
//! 512-frame / 16 streams — stream-count scaling). **SCN-D** is the
//! offline declared-precision evaluation mode `segment_law` measures,
//! not a separate scenario shape. Every `BenchmarkId` is keyed by
//! scenario label (`scn_a`/`scn_b`/`scn_c`) so each method reports
//! one cell per scenario.
//!
//! Event Chunks are measured at four absolute-grid strides —
//! `stride_8` / `stride_32` / `stride_128` / `stride_512`. The 512
//! stride is the block-rate baseline (one event per stream per block,
//! equivalent to today's offset-0 `TimedEvent` path); finer strides
//! trace the rate-vs-precision-vs-cost trade-off the budget table
//! reports. `reference/ideal_eval` times the shared oracle
//! (`scenario.ideal`) per stream per sample — the denominator the
//! produce paths are read against.
//!
//! Each cell batches `BATCH` blocks per timed iteration with
//! `black_box` suppression and reports `Throughput::Elements(BATCH)`
//! (one element = one block; `reference` reports stream×frame
//! elements). Sequential state (segment cursors, held values)
//! persists across iterations exactly like a running plugin; produce
//! and consume are benchmarked in separate cells because they run on
//! different sides of the wire.
//!
//! Run-start environment metadata (OS / CPU / cores / rustc /
//! criterion / crate version) plus the analytic scenario table
//! (wire bytes, resident bytes, chunk-error bound per stride) is
//! printed to stdout exactly once, for transcription into the
//! experiment log / `evidence/rf318/`.
//!
//! - **filter**: `cargo bench -p ruviform-audio-plugin-bridge --
//!   control_delivery_poc -- <filter>` (e.g. `param_ramp`,
//!   `stride_32`, `scn_b`) selects matching benchmarks — the
//!   quick-run convention.

// Same bounded-scenario justification as the `control_delivery_poc`
// module's casts: frame indices, strides and stream counts are far
// inside f64's 53-bit mantissa and usize's range.
#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "scenario constants are bounded well inside f64's 53-bit mantissa \
              and usize's range"
)]

use std::hint::black_box;
use std::sync::Once;
use std::time::Duration;

use criterion::{
    BenchmarkId, Criterion, Throughput, criterion_group, criterion_main, measurement::WallTime,
};
use ruviform_audio_plugin_bridge::control_delivery_poc::{
    BufferDelivery, ChunkDelivery, ControlDeliveryScenario, F32BufferDelivery, PocRampDescriptor,
    RampDelivery, SegmentLawDelivery,
};

/// Blocks per timed iteration.
const BATCH: u64 = 64;

/// The declared scenario set — SCN-A/B/C shapes from the design doc's
/// scenario table, each keyed by a label that becomes the criterion
/// `BenchmarkId` parameter.
const SCENARIOS: [(&str, ControlDeliveryScenario); 3] = [
    ("scn_a", ControlDeliveryScenario::RF_TEST_48K_512),
    ("scn_b", ControlDeliveryScenario::RF_TEST_48K_128),
    ("scn_c", ControlDeliveryScenario::RF_TEST_48K_512_S16),
];

/// Chunk-grid strides under test — 512 is the block-rate baseline.
const STRIDES: [u64; 4] = [8, 32, 128, 512];

/// Creates the per-group `BenchmarkGroup` with the reduced `PoC`
/// time budget — same shape as `ruviform-rt`'s `rt_observability_poc`
/// and `ruviform-math`'s `simd_poc` harnesses.
fn poc_group<'a>(c: &'a mut Criterion, name: &str) -> criterion::BenchmarkGroup<'a, WallTime> {
    let mut group = c.benchmark_group(name);
    group
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(1))
        .sample_size(20);
    group
}

/// Prints the run-start environment block plus the analytic scenario
/// table to stdout exactly once; the experiment log transcribes it.
fn print_env_metadata() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        println!("=== control_delivery_poc bench environment ===");
        println!("os: {} {}", std::env::consts::OS, std::env::consts::ARCH);
        println!("cpu: {}", cpu_model());
        println!("cores: {}", core_count());
        println!("rustc: {}", rustc_version());
        println!("criterion: {}", criterion_version());
        println!(
            "ruviform-audio-plugin-bridge: {}",
            env!("CARGO_PKG_VERSION")
        );
        println!("scenarios:");
        for (label, scenario) in SCENARIOS {
            println!("  {label}: {scenario:?}");
        }
        println!(
            "size_of: Event={}B PocRampDescriptor={}B ControlShape={}B",
            size_of::<ruviform_plugin_core::Event>(),
            size_of::<PocRampDescriptor>(),
            size_of::<ruviform_plugin_core::ControlShape>(),
        );
        println!("--- analytic per-block table (block_start = 0, aligned) ---");
        for (label, scenario) in SCENARIOS {
            let frames = scenario.block_frames;
            let frames_u64 = frames as u64;
            let streams = scenario.stream_count;
            println!("[{label}] block_frames={frames} stream_count={streams}");
            let mut desc = descriptor_scratch(scenario);
            let mut ramp = RampDelivery::new(scenario, 0);
            ramp.produce_block(0, frames_u64, &mut desc);
            println!(
                "  param_ramp       : transient={}B resident={}B descriptors={}",
                ramp.transient_wire_bytes(),
                ramp.resident_bytes(),
                ramp.last_descriptor_count(),
            );
            for stride in STRIDES {
                let sc = ControlDeliveryScenario {
                    chunk_stride_frames: stride,
                    ..scenario
                };
                let mut chunks = ChunkDelivery::new(sc, 0);
                chunks.produce_block(0, frames_u64);
                println!(
                    "  event_chunks/{stride:<4}: transient={}B resident={}B events={} bound={:.3e}",
                    chunks.transient_wire_bytes(),
                    chunks.resident_bytes(),
                    chunks.events().len(),
                    sc.max_slope_per_frame() * stride as f64,
                );
            }
            let buffer = BufferDelivery::new(scenario);
            println!(
                "  per_sample_buf64 : transient={}B resident={}B",
                buffer.transient_wire_bytes(frames),
                buffer.resident_bytes(),
            );
            let buffer32 = F32BufferDelivery::new(scenario);
            println!(
                "  per_sample_buf32 : transient={}B resident={}B",
                buffer32.transient_wire_bytes(frames),
                buffer32.resident_bytes(),
            );
            let mut law = SegmentLawDelivery::new(scenario, 0);
            law.produce_block(0, frames_u64, &mut desc);
            println!(
                "  segment_law      : transient={}B resident={}B descriptors={}",
                law.transient_wire_bytes(),
                law.resident_bytes(),
                law.last_descriptor_count(),
            );
        }
    });
}

/// CPU model name for the environment block (brand string when available).
#[cfg(target_os = "windows")]
fn cpu_model() -> String {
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

/// Worst-case descriptor scratch for one block of `scenario` — every
/// stream may cross one segment boundary (segments are far longer
/// than a block in these scenarios, so the common case emits zero).
fn descriptor_scratch(scenario: ControlDeliveryScenario) -> Vec<PocRampDescriptor> {
    vec![
        PocRampDescriptor {
            param_id: 0,
            at_frame: 0,
            start_value: 0.0,
            end_value: 0.0,
            interpolation: ruviform_plugin_core::ControlInterpolation::Linear,
        };
        scenario.stream_count
            * scenario
                .block_frames
                .div_ceil(scenario.segment_frames() as usize)
            + scenario.stream_count
    ]
}

fn bench_param_ramp(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "param_ramp");
    group.throughput(Throughput::Elements(BATCH));

    for (label, scenario) in SCENARIOS {
        group.bench_with_input(BenchmarkId::new("produce", label), &scenario, |b, sc| {
            let frames_u64 = sc.block_frames as u64;
            let mut delivery = RampDelivery::new(*sc, 0);
            let mut descriptors = descriptor_scratch(*sc);
            let mut block_start = 0u64;
            let mut emitted = 0usize;
            b.iter(|| {
                for _ in 0..BATCH {
                    emitted += delivery.produce_block(block_start, frames_u64, &mut descriptors);
                    block_start += frames_u64;
                }
                black_box(emitted);
            });
        });

        group.bench_with_input(BenchmarkId::new("consume", label), &scenario, |b, sc| {
            let frames = sc.block_frames;
            let mut delivery = RampDelivery::new(*sc, 0);
            let mut applied = vec![0.0; sc.stream_count * frames];
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    delivery.consume_block(frames, &mut applied);
                    acc += applied[0] + applied[frames - 1];
                }
                black_box(acc);
            });
        });
    }
}

fn bench_event_chunks(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "event_chunks");
    group.throughput(Throughput::Elements(BATCH));

    for (label, scenario) in SCENARIOS {
        for stride in STRIDES {
            let scenario = ControlDeliveryScenario {
                chunk_stride_frames: stride,
                ..scenario
            };
            let id = format!("{label}/stride_{stride}");
            group.bench_with_input(BenchmarkId::new("produce", &id), &scenario, |b, sc| {
                let frames_u64 = sc.block_frames as u64;
                let mut delivery = ChunkDelivery::new(*sc, 0);
                let mut block_start = 0u64;
                let mut events = 0usize;
                b.iter(|| {
                    for _ in 0..BATCH {
                        delivery.produce_block(block_start, frames_u64);
                        events += delivery.events().len();
                        block_start += frames_u64;
                    }
                    black_box(events);
                });
            });
            group.bench_with_input(BenchmarkId::new("consume", &id), &scenario, |b, sc| {
                let frames = sc.block_frames;
                let mut delivery = ChunkDelivery::new(*sc, 0);
                delivery.produce_block(0, frames as u64);
                let mut applied = vec![0.0; sc.stream_count * frames];
                let mut acc = 0.0f64;
                b.iter(|| {
                    for _ in 0..BATCH {
                        delivery.consume_block(frames, &mut applied);
                        acc += applied[0] + applied[frames - 1];
                    }
                    black_box(acc);
                });
            });
        }
    }
}

fn bench_per_sample_buffer(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "per_sample_buffer");
    group.throughput(Throughput::Elements(BATCH));

    for (label, scenario) in SCENARIOS {
        group.bench_with_input(BenchmarkId::new("produce", label), &scenario, |b, sc| {
            let frames = sc.block_frames;
            let mut delivery = BufferDelivery::new(*sc);
            let mut block_start = 0u64;
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    delivery.produce_block(block_start, frames);
                    acc += delivery.values()[0];
                    block_start += frames as u64;
                }
                black_box(acc);
            });
        });

        group.bench_with_input(BenchmarkId::new("consume", label), &scenario, |b, sc| {
            let frames = sc.block_frames;
            let mut delivery = BufferDelivery::new(*sc);
            delivery.produce_block(0, frames);
            let mut applied = vec![0.0; sc.stream_count * frames];
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    delivery.consume_block(frames, &mut applied);
                    acc += applied[0] + applied[frames - 1];
                }
                black_box(acc);
            });
        });
    }
}

fn bench_per_sample_buffer_f32(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "per_sample_buffer_f32");
    group.throughput(Throughput::Elements(BATCH));

    for (label, scenario) in SCENARIOS {
        group.bench_with_input(BenchmarkId::new("produce", label), &scenario, |b, sc| {
            let frames = sc.block_frames;
            let mut delivery = F32BufferDelivery::new(*sc);
            let mut block_start = 0u64;
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    delivery.produce_block(block_start, frames);
                    acc += f64::from(delivery.values()[0]);
                    block_start += frames as u64;
                }
                black_box(acc);
            });
        });

        group.bench_with_input(BenchmarkId::new("consume", label), &scenario, |b, sc| {
            let frames = sc.block_frames;
            let mut delivery = F32BufferDelivery::new(*sc);
            delivery.produce_block(0, frames);
            let mut applied = vec![0.0; sc.stream_count * frames];
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    delivery.consume_block(frames, &mut applied);
                    acc += applied[0] + applied[frames - 1];
                }
                black_box(acc);
            });
        });
    }
}

fn bench_segment_law(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "segment_law");
    group.throughput(Throughput::Elements(BATCH));

    for (label, scenario) in SCENARIOS {
        group.bench_with_input(BenchmarkId::new("produce", label), &scenario, |b, sc| {
            let frames_u64 = sc.block_frames as u64;
            let mut delivery = SegmentLawDelivery::new(*sc, 0);
            let mut descriptors = descriptor_scratch(*sc);
            let mut block_start = 0u64;
            let mut emitted = 0usize;
            b.iter(|| {
                for _ in 0..BATCH {
                    emitted += delivery.produce_block(block_start, frames_u64, &mut descriptors);
                    block_start += frames_u64;
                }
                black_box(emitted);
            });
        });

        group.bench_with_input(BenchmarkId::new("consume", label), &scenario, |b, sc| {
            let frames = sc.block_frames;
            let mut delivery = SegmentLawDelivery::new(*sc, 0);
            let mut applied = vec![0.0; sc.stream_count * frames];
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    delivery.consume_block(frames, &mut applied);
                    acc += applied[0] + applied[frames - 1];
                }
                black_box(acc);
            });
        });
    }
}

fn bench_reference(c: &mut Criterion) {
    print_env_metadata();

    // One group per scenario so `Throughput::Elements` can stay in
    // stream×frame units (the per-sample normalization the produce
    // paths are read against) even though block size and stream count
    // differ across scenarios.
    for (label, scenario) in SCENARIOS {
        let mut group = poc_group(c, &format!("reference/{label}"));
        group.throughput(Throughput::Elements(
            BATCH * scenario.stream_count as u64 * scenario.block_frames as u64,
        ));

        // The shared oracle itself — `ideal(stream, frame)` per stream
        // per sample. Reference denominator for the produce paths.
        group.bench_function("ideal_eval", |b| {
            let frames = scenario.block_frames;
            let streams = scenario.stream_count;
            let mut applied = vec![0.0; streams * frames];
            let mut block_start = 0u64;
            let mut acc = 0.0f64;
            b.iter(|| {
                for _ in 0..BATCH {
                    for stream in 0..streams {
                        for (i, sample) in applied[stream * frames..(stream + 1) * frames]
                            .iter_mut()
                            .enumerate()
                        {
                            *sample = scenario.ideal(stream, block_start + i as u64);
                        }
                    }
                    acc += applied[0];
                    block_start += frames as u64;
                }
                black_box(acc);
            });
        });
    }
}

criterion_group!(
    benches,
    bench_param_ramp,
    bench_event_chunks,
    bench_per_sample_buffer,
    bench_per_sample_buffer_f32,
    bench_segment_law,
    bench_reference
);
criterion_main!(benches);
