//! Audio-rate control delivery `PoC` benchmark harness (Issue #318).
//!
//! Measures the Issue's three candidate wire representations of the
//! `ControlStreamSegment` contract — **Param Ramp** / **Event
//! Chunks** / **Per-sample Buffer** — over the deterministic
//! `ControlDeliveryScenario::RF_TEST_48K_512` scenario, timing both
//! phases per method:
//!
//! - `produce` — consumer (non-RT plan-build) side: descriptor /
//!   event / dense-value generation for one block.
//! - `consume` — plugin (RT-callback) side: per-sample evaluation /
//!   hold / copy into the applied-value window.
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
//! (one element = one 512-frame × 4-stream block). Sequential state
//! (segment cursors, held values) persists across iterations exactly
//! like a running plugin; produce and consume are benchmarked in
//! separate cells because they run on different sides of the wire.
//!
//! Run-start environment metadata (OS / CPU / cores / rustc /
//! criterion / crate version) plus the analytic scenario table
//! (wire bytes, resident bytes, chunk-error bound per stride) is
//! printed to stdout exactly once, for transcription into the
//! experiment log / `evidence/rf318/`.
//!
//! - **filter**: `cargo bench -p ruviform-audio-plugin-bridge --
//!   control_delivery_poc -- <filter>` (e.g. `param_ramp`,
//!   `stride_32`) selects matching benchmarks — the quick-run
//!   convention.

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
    BufferDelivery, ChunkDelivery, ControlDeliveryScenario, PocRampDescriptor, RampDelivery,
};

/// Blocks per timed iteration.
const BATCH: u64 = 64;

const SCENARIO: ControlDeliveryScenario = ControlDeliveryScenario::RF_TEST_48K_512;
const FRAMES: usize = SCENARIO.block_frames;
const FRAMES_U64: u64 = FRAMES as u64;
const STREAMS: usize = SCENARIO.stream_count;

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
        println!("scenario: {SCENARIO:?}");
        println!(
            "size_of: Event={}B PocRampDescriptor={}B",
            size_of::<ruviform_plugin_core::Event>(),
            size_of::<PocRampDescriptor>(),
        );
        println!("--- analytic per-block table (block_start = 0, aligned) ---");
        let mut ramp = RampDelivery::new(SCENARIO, 0);
        let mut desc = descriptor_scratch();
        ramp.produce_block(0, FRAMES_U64, &mut desc);
        println!(
            "param_ramp     : transient={}B resident={}B descriptors={}",
            ramp.transient_wire_bytes(),
            ramp.resident_bytes(),
            ramp.last_descriptor_count(),
        );
        for stride in STRIDES {
            let scenario = ControlDeliveryScenario {
                chunk_stride_frames: stride,
                ..SCENARIO
            };
            let mut chunks = ChunkDelivery::new(scenario, 0);
            chunks.produce_block(0, FRAMES_U64);
            let events = chunks.events().len();
            println!(
                "event_chunks/{stride:<4}: transient={}B resident={}B events={} bound={:.3e}",
                chunks.transient_wire_bytes(),
                chunks.resident_bytes(),
                events,
                scenario.max_slope_per_frame() * stride as f64,
            );
        }
        let buffer = BufferDelivery::new(SCENARIO);
        println!(
            "per_sample_buf : transient={}B resident={}B",
            buffer.transient_wire_bytes(FRAMES),
            buffer.resident_bytes(),
        );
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

/// Worst-case descriptor scratch for one block — every stream may
/// cross one segment boundary (segments are far longer than a block
/// in this scenario, so the common case emits zero).
fn descriptor_scratch() -> Vec<PocRampDescriptor> {
    vec![
        PocRampDescriptor {
            param_id: 0,
            at_frame: 0,
            start_value: 0.0,
            end_value: 0.0,
            interpolation: ruviform_plugin_core::ControlInterpolation::Linear,
        };
        STREAMS * FRAMES.div_ceil(SCENARIO.segment_frames() as usize) + STREAMS
    ]
}

fn bench_param_ramp(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "param_ramp");
    group.throughput(Throughput::Elements(BATCH));

    group.bench_function("produce", |b| {
        let mut delivery = RampDelivery::new(SCENARIO, 0);
        let mut descriptors = descriptor_scratch();
        let mut block_start = 0u64;
        let mut emitted = 0usize;
        b.iter(|| {
            for _ in 0..BATCH {
                emitted += delivery.produce_block(block_start, FRAMES_U64, &mut descriptors);
                block_start += FRAMES_U64;
            }
            black_box(emitted);
        });
    });

    group.bench_function("consume", |b| {
        let mut delivery = RampDelivery::new(SCENARIO, 0);
        let mut applied = vec![0.0; STREAMS * FRAMES];
        let mut acc = 0.0f64;
        b.iter(|| {
            for _ in 0..BATCH {
                delivery.consume_block(FRAMES, &mut applied);
                acc += applied[0] + applied[FRAMES - 1];
            }
            black_box(acc);
        });
    });
}

fn bench_event_chunks(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "event_chunks");
    group.throughput(Throughput::Elements(BATCH));

    for stride in STRIDES {
        let scenario = ControlDeliveryScenario {
            chunk_stride_frames: stride,
            ..SCENARIO
        };
        let id = format!("stride_{stride}");
        group.bench_with_input(
            BenchmarkId::new("produce", &id),
            &scenario,
            |b, scenario| {
                let mut delivery = ChunkDelivery::new(*scenario, 0);
                let mut block_start = 0u64;
                let mut events = 0usize;
                b.iter(|| {
                    for _ in 0..BATCH {
                        delivery.produce_block(block_start, FRAMES_U64);
                        events += delivery.events().len();
                        block_start += FRAMES_U64;
                    }
                    black_box(events);
                });
            },
        );
        group.bench_with_input(
            BenchmarkId::new("consume", &id),
            &scenario,
            |b, scenario| {
                let mut delivery = ChunkDelivery::new(*scenario, 0);
                delivery.produce_block(0, FRAMES_U64);
                let mut applied = vec![0.0; STREAMS * FRAMES];
                let mut acc = 0.0f64;
                b.iter(|| {
                    for _ in 0..BATCH {
                        delivery.consume_block(FRAMES, &mut applied);
                        acc += applied[0] + applied[FRAMES - 1];
                    }
                    black_box(acc);
                });
            },
        );
    }
}

fn bench_per_sample_buffer(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "per_sample_buffer");
    group.throughput(Throughput::Elements(BATCH));

    group.bench_function("produce", |b| {
        let mut delivery = BufferDelivery::new(SCENARIO);
        let mut block_start = 0u64;
        let mut acc = 0.0f64;
        b.iter(|| {
            for _ in 0..BATCH {
                delivery.produce_block(block_start, FRAMES);
                acc += delivery.values()[0];
                block_start += FRAMES_U64;
            }
            black_box(acc);
        });
    });

    group.bench_function("consume", |b| {
        let mut delivery = BufferDelivery::new(SCENARIO);
        delivery.produce_block(0, FRAMES);
        let mut applied = vec![0.0; STREAMS * FRAMES];
        let mut acc = 0.0f64;
        b.iter(|| {
            for _ in 0..BATCH {
                delivery.consume_block(FRAMES, &mut applied);
                acc += applied[0] + applied[FRAMES - 1];
            }
            black_box(acc);
        });
    });
}

fn bench_reference(c: &mut Criterion) {
    print_env_metadata();
    let mut group = poc_group(c, "reference");
    group.throughput(Throughput::Elements(BATCH * STREAMS as u64 * FRAMES as u64));

    // The shared oracle itself — `ideal(stream, frame)` per stream
    // per sample. Reference denominator for the produce paths.
    group.bench_function("ideal_eval", |b| {
        let mut applied = vec![0.0; STREAMS * FRAMES];
        let mut block_start = 0u64;
        let mut acc = 0.0f64;
        b.iter(|| {
            for _ in 0..BATCH {
                for stream in 0..STREAMS {
                    for (i, sample) in applied[stream * FRAMES..(stream + 1) * FRAMES]
                        .iter_mut()
                        .enumerate()
                    {
                        *sample = SCENARIO.ideal(stream, block_start + i as u64);
                    }
                }
                acc += applied[0];
                block_start += FRAMES_U64;
            }
            black_box(acc);
        });
    });
}

criterion_group!(
    benches,
    bench_param_ramp,
    bench_event_chunks,
    bench_per_sample_buffer,
    bench_reference
);
criterion_main!(benches);
