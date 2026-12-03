#![cfg(windows)]

//! rf#1118 診断用 CPAL/WASAPI render-only raw clock probe。
//!
//! 本テストは production adapter `ruviform-audio-device` の公開 API 経由で
//! output stream を開き、同一 stream について adapter 観測 timestamp と
//! vendored CPAL の test-only raw event を記録する。診断専用であり、
//! production timestamp 契約や consumer oracle を変更しない。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ruviform_audio_core::device::{
    BufferSize, Device, DeviceEnumerator, DeviceError, OutputDataCallback, OutputErrorCallback,
    OutputStreamConfig,
};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_device::default_host;
use ruviform_audio_test::clock::{JitterSpec, VirtualClockConfig};
use ruviform_audio_test::metadata::{
    CaseRequirement, CaseResult, EnvironmentKind, RunMetadata, RunParameters, VerificationLevel,
};
use ruviform_media_core::MediaTime;
use serde::Serialize;
use serde_json::{Value, json};

const CASE_ID: &str = "rf1118.audio.virtual-endpoint.cpal-wasapi-scheduling-probe";
const DIAGNOSTICS_ENV: &str = "CPAL_RF1118_DIAGNOSTICS_DIR";
const CASE_FILTER_ENV: &str = "RF1118_CPAL_CASES";
const OUTPUT_ENDPOINT_NAME_ENV: &str = "RF1118_OUTPUT_ENDPOINT_NAME";
const OUTPUT_ENDPOINT_HINTS_ENV: &str = "RF1118_OUTPUT_ENDPOINT_HINTS";
const COMPARISON_DRIVER_ENV: &str = "RF1118_COMPARISON_DRIVER_KIND";
const OBSERVATION_MS: u64 = 1_200;
const DEFAULT_INJECTION_WAKE_INDEX: u64 = 32;
const BURST_INTERVAL_NS: i64 = 100_000;
const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
const REQUESTED_FRAMES: usize = 480;
const ADAPTER_LOG_CAPACITY: usize = 2_048;
const CPAL_EVENT_CAPACITY: usize = 1_024;
const FLUSH_POLL_INTERVAL_MS: u64 = 20;
const FLUSH_POLL_TIMEOUT_MS: u64 = 2_000;
const MODEL_RESIDUAL_LIMIT: usize = 8;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TriggerStatus {
    Burst,
    NoTrigger,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
enum CaseVerdict {
    Pass,
    Fail,
    NotRun,
    Unsupported,
}

impl CaseVerdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "Pass",
            Self::Fail => "Fail",
            Self::NotRun => "NotRun",
            Self::Unsupported => "Unsupported",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CpalCaseSpec {
    label: &'static str,
    family: &'static str,
    iteration: u8,
    initial_delay_us: u64,
    post_burst_delay_us: Option<u64>,
    injection_wake_index: u64,
    native_phase_offset_us: u64,
}

fn cpal_case_matrix() -> Vec<CpalCaseSpec> {
    let mut cases = Vec::with_capacity(14);
    cases.push(CpalCaseSpec {
        label: "r01-control",
        family: "R01",
        iteration: 1,
        initial_delay_us: 0,
        post_burst_delay_us: None,
        injection_wake_index: DEFAULT_INJECTION_WAKE_INDEX,
        native_phase_offset_us: 0,
    });
    for delay in [15_000_u64, 25_000_u64] {
        for iteration in 1..=2 {
            cases.push(CpalCaseSpec {
                label: if delay == 15_000 {
                    if iteration == 1 {
                        "r02-delay15ms-iter1"
                    } else {
                        "r02-delay15ms-iter2"
                    }
                } else if iteration == 1 {
                    "r02-delay25ms-iter1"
                } else {
                    "r02-delay25ms-iter2"
                },
                family: "R02",
                iteration,
                initial_delay_us: delay,
                post_burst_delay_us: None,
                injection_wake_index: DEFAULT_INJECTION_WAKE_INDEX,
                native_phase_offset_us: 0,
            });
        }
    }
    for (label, delay) in [
        ("r03-post7ms", 7_000_u64),
        ("r03-post8_47ms", 8_470_u64),
        ("r03-post10ms", 10_000_u64),
        ("r03-post12ms", 12_000_u64),
    ] {
        cases.push(CpalCaseSpec {
            label,
            family: "R03",
            iteration: 1,
            initial_delay_us: 25_000,
            post_burst_delay_us: Some(delay),
            injection_wake_index: DEFAULT_INJECTION_WAKE_INDEX,
            native_phase_offset_us: 0,
        });
    }
    // CPAL probe の R04 は test-spec に従い 25 ms 遅延を固定し、native の
    // write phase offset の代わりに注入 wake index だけを 32〜35 に変える。
    // native R04 と同一位相掃引ではないため summary に明記する。
    for (label, phase, wake_index) in [
        ("r04-phase0ms", 0_u64, 32_u64),
        ("r04-phase2ms", 2_000_u64, 33_u64),
        ("r04-phase5ms", 5_000_u64, 34_u64),
        ("r04-phase8ms", 8_000_u64, 35_u64),
    ] {
        cases.push(CpalCaseSpec {
            label,
            family: "R04",
            iteration: 1,
            initial_delay_us: 25_000,
            post_burst_delay_us: None,
            injection_wake_index: wake_index,
            native_phase_offset_us: phase,
        });
    }
    cases.push(CpalCaseSpec {
        label: "r08-cpal-raw",
        family: "R08-cpal",
        iteration: 1,
        initial_delay_us: 0,
        post_burst_delay_us: None,
        injection_wake_index: DEFAULT_INJECTION_WAKE_INDEX,
        native_phase_offset_us: 0,
    });
    cases
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
struct AdapterTimestampEvent {
    callback_index: u64,
    frames: u64,
    callback_ns: i64,
    playback_ns: Option<i64>,
    host_monotonic_ns: u64,
    supply_frame_cursor: u64,
}

struct AdapterTimestampLog {
    next: AtomicU64,
    overflow: AtomicU64,
    callback_index: [AtomicU64; ADAPTER_LOG_CAPACITY],
    frames: [AtomicU64; ADAPTER_LOG_CAPACITY],
    callback_ns: [AtomicI64; ADAPTER_LOG_CAPACITY],
    playback_present: [AtomicU64; ADAPTER_LOG_CAPACITY],
    playback_ns: [AtomicI64; ADAPTER_LOG_CAPACITY],
    host_monotonic_ns: [AtomicU64; ADAPTER_LOG_CAPACITY],
    supply_frame_cursor: [AtomicU64; ADAPTER_LOG_CAPACITY],
}

impl AdapterTimestampLog {
    fn new() -> Self {
        Self {
            next: AtomicU64::new(0),
            overflow: AtomicU64::new(0),
            callback_index: std::array::from_fn(|_| AtomicU64::new(u64::MAX)),
            frames: std::array::from_fn(|_| AtomicU64::new(0)),
            callback_ns: std::array::from_fn(|_| AtomicI64::new(i64::MIN)),
            playback_present: std::array::from_fn(|_| AtomicU64::new(0)),
            playback_ns: std::array::from_fn(|_| AtomicI64::new(i64::MIN)),
            host_monotonic_ns: std::array::from_fn(|_| AtomicU64::new(u64::MAX)),
            supply_frame_cursor: std::array::from_fn(|_| AtomicU64::new(u64::MAX)),
        }
    }

    fn record(&self, event: AdapterTimestampEvent) {
        let slot = self.next.fetch_add(1, Ordering::Relaxed);
        let Ok(index) = usize::try_from(slot) else {
            self.overflow.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if index >= ADAPTER_LOG_CAPACITY {
            self.overflow.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.callback_index[index].store(event.callback_index, Ordering::Relaxed);
        self.frames[index].store(event.frames, Ordering::Relaxed);
        self.callback_ns[index].store(event.callback_ns, Ordering::Relaxed);
        self.playback_present[index]
            .store(u64::from(event.playback_ns.is_some()), Ordering::Relaxed);
        self.playback_ns[index].store(event.playback_ns.unwrap_or(i64::MIN), Ordering::Relaxed);
        self.host_monotonic_ns[index].store(event.host_monotonic_ns, Ordering::Relaxed);
        self.supply_frame_cursor[index].store(event.supply_frame_cursor, Ordering::Relaxed);
    }

    fn events(&self) -> Vec<AdapterTimestampEvent> {
        let len = self
            .next
            .load(Ordering::Relaxed)
            .min(u64::try_from(ADAPTER_LOG_CAPACITY).unwrap_or(u64::MAX));
        (0..len)
            .map(|slot| {
                let index = usize::try_from(slot).unwrap_or(usize::MAX);
                let playback_present = self.playback_present[index].load(Ordering::Relaxed) != 0;
                let playback_ns = self.playback_ns[index].load(Ordering::Relaxed);
                AdapterTimestampEvent {
                    callback_index: self.callback_index[index].load(Ordering::Relaxed),
                    frames: self.frames[index].load(Ordering::Relaxed),
                    callback_ns: self.callback_ns[index].load(Ordering::Relaxed),
                    playback_ns: playback_present.then_some(playback_ns),
                    host_monotonic_ns: self.host_monotonic_ns[index].load(Ordering::Relaxed),
                    supply_frame_cursor: self.supply_frame_cursor[index].load(Ordering::Relaxed),
                }
            })
            .collect()
    }

    fn overflow_count(&self) -> u64 {
        self.overflow.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
struct AdapterErrorCounts {
    total: AtomicU64,
    xrun: AtomicU64,
    stream_invalidated: AtomicU64,
    backend: AtomicU64,
    other: AtomicU64,
}

struct AdapterProbe {
    log: AdapterTimestampLog,
    callbacks: AtomicU64,
    supplied_frames: AtomicU64,
    errors: AdapterErrorCounts,
    host_origin: Instant,
}

impl AdapterProbe {
    fn new() -> Self {
        Self {
            log: AdapterTimestampLog::new(),
            callbacks: AtomicU64::new(0),
            supplied_frames: AtomicU64::new(0),
            errors: AdapterErrorCounts::default(),
            host_origin: Instant::now(),
        }
    }

    fn host_monotonic_ns(&self) -> u64 {
        u64::try_from(
            self.host_origin
                .elapsed()
                .as_nanos()
                .min(u128::from(u64::MAX)),
        )
        .unwrap_or(u64::MAX)
    }

    fn error_summary(&self) -> Value {
        json!({
            "total": self.errors.total.load(Ordering::Relaxed),
            "xrun": self.errors.xrun.load(Ordering::Relaxed),
            "stream_invalidated": self.errors.stream_invalidated.load(Ordering::Relaxed),
            "backend": self.errors.backend.load(Ordering::Relaxed),
            "other": self.errors.other.load(Ordering::Relaxed),
        })
    }
}

fn output_data_callback(probe: Arc<AdapterProbe>) -> OutputDataCallback {
    Box::new(move |out, info| {
        let frames = out.frames();
        let callback_index = probe.callbacks.fetch_add(1, Ordering::Relaxed);
        let supply_frame_cursor = probe
            .supplied_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
        probe.log.record(AdapterTimestampEvent {
            callback_index,
            frames: frames as u64,
            callback_ns: info.timestamp.callback.value(),
            playback_ns: info.timestamp.playback.map(MediaTime::value),
            host_monotonic_ns: probe.host_monotonic_ns(),
            supply_frame_cursor,
        });
        // adapter は callback 前の scratch を zero-fill するため、ここで無垢な
        // silence を書き戻す必要はない。診断対象は音声内容ではなく timestamp 系列である。
    })
}

fn output_error_callback(probe: Arc<AdapterProbe>) -> OutputErrorCallback {
    Box::new(move |error: DeviceError| {
        probe.errors.total.fetch_add(1, Ordering::Relaxed);
        match error {
            DeviceError::Xrun => {
                probe.errors.xrun.fetch_add(1, Ordering::Relaxed);
            }
            DeviceError::StreamInvalidated => {
                probe
                    .errors
                    .stream_invalidated
                    .fetch_add(1, Ordering::Relaxed);
            }
            DeviceError::Backend(_) => {
                probe.errors.backend.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                probe.errors.other.fetch_add(1, Ordering::Relaxed);
            }
        }
    })
}

struct EndpointCandidate {
    name: String,
    id: String,
    host_name: String,
    default_format_debug: Option<String>,
    default_format_error: Option<String>,
    supported_range_count: Option<usize>,
    supported_query_error: Option<String>,
    device: Box<dyn Device>,
}

const VIRTUAL_NAME_HINTS: &[&str] = &[
    "vb-cable",
    "vb audio",
    "vb-audio",
    "cable input",
    "cable output",
    "hi-fi cable",
    "hifi-cable",
    "virtual audio cable",
    "voicemeeter",
];

fn is_virtual_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    VIRTUAL_NAME_HINTS.iter().any(|hint| lower.contains(hint))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EndpointSelectionPolicy {
    DefaultVirtualHints,
    ExactName(String),
    HintList(Vec<String>),
}

impl EndpointSelectionPolicy {
    fn from_env() -> Self {
        if let Ok(exact) = env::var(OUTPUT_ENDPOINT_NAME_ENV) {
            let exact = exact.trim().to_owned();
            if !exact.is_empty() {
                return Self::ExactName(exact);
            }
        }
        if let Ok(hints) = env::var(OUTPUT_ENDPOINT_HINTS_ENV) {
            let hints = hints
                .split(',')
                .map(str::trim)
                .filter(|hint| !hint.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if !hints.is_empty() {
                return Self::HintList(hints);
            }
        }
        Self::DefaultVirtualHints
    }

    fn matches(&self, name: &str) -> bool {
        match self {
            Self::DefaultVirtualHints => is_virtual_name(name),
            Self::ExactName(expected) => name.eq_ignore_ascii_case(expected),
            Self::HintList(hints) => {
                let lower = name.to_lowercase();
                hints
                    .iter()
                    .any(|hint| lower.contains(&hint.to_lowercase()))
            }
        }
    }

    fn description(&self) -> String {
        match self {
            Self::DefaultVirtualHints => {
                "default virtual-name hints (cable/vb/voicemeeter family)".to_owned()
            }
            Self::ExactName(expected) => format!(
                "exact case-insensitive endpoint name from {OUTPUT_ENDPOINT_NAME_ENV}: {expected}"
            ),
            Self::HintList(hints) => format!(
                "case-insensitive substring hints from {OUTPUT_ENDPOINT_HINTS_ENV}: {}",
                hints.join(",")
            ),
        }
    }
}

fn select_render_endpoint() -> Result<Option<EndpointCandidate>, String> {
    let selection_policy = EndpointSelectionPolicy::from_env();
    let host = default_host().map_err(|error| format!("default_host() failed: {error}"))?;
    let host_name = host.name().to_owned();
    let devices = host
        .output_devices()
        .map_err(|error| format!("output_devices() failed: {error}"))?;
    for device in devices {
        let Ok(name) = device.name() else {
            continue;
        };
        if !selection_policy.matches(&name) {
            continue;
        }
        let id = device
            .id()
            .ok()
            .flatten()
            .map_or_else(|| "?".to_owned(), |device_id| format!("{device_id:?}"));
        let (default_format_debug, default_format_error) = match device.default_output_format() {
            Ok(format) => (Some(format!("{format:?}")), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let (supported_range_count, supported_query_error) = match device.supported_output_formats()
        {
            Ok(formats) => (Some(formats.len()), None),
            Err(error) => (None, Some(error.to_string())),
        };
        return Ok(Some(EndpointCandidate {
            name,
            id,
            host_name,
            default_format_debug,
            default_format_error,
            supported_range_count,
            supported_query_error,
            device,
        }));
    }
    Ok(None)
}

fn fixed_format() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(SAMPLE_RATE).expect("48 kHz is a valid sample rate"),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

fn artifact_paths(case_label: &str) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    (
        root.join(format!("cpal-wasapi-events-{case_label}.jsonl")),
        root.join(format!("cpal-wasapi-summary-{case_label}.json")),
    )
}

fn write_current_case(
    diagnostics_dir: &Path,
    spec: CpalCaseSpec,
    output_path: &Path,
) -> Result<(), String> {
    let post_burst = spec
        .post_burst_delay_us
        .map_or_else(String::new, |value| value.to_string());
    let text = format!(
        "case_label={}\noutput_path={}\ninitial_delay_us={}\npost_burst_delay_us={}\ninjection_wake_index={}\n",
        spec.label,
        output_path.display(),
        spec.initial_delay_us,
        post_burst,
        spec.injection_wake_index,
    );
    fs::write(diagnostics_dir.join("current-case.properties"), text)
        .map_err(|error| format!("current-case.properties write failed: {error}"))
}

// flush 完了判定は「poll したか」「file が出たか」「flush event を見たか」
// 「timeout したか」の直交状態を個別に残す必要がある。
#[expect(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Default, Serialize)]
struct FlushWait {
    polled: bool,
    poll_attempts: u64,
    waited_ms: u64,
    file_appeared: bool,
    saw_diagnostics_flush: bool,
    timed_out: bool,
}

fn wait_for_events_file(path: &Path) -> FlushWait {
    let started = Instant::now();
    let mut result = FlushWait {
        polled: true,
        ..FlushWait::default()
    };
    loop {
        result.poll_attempts += 1;
        if let Ok(metadata) = fs::metadata(path)
            && metadata.len() > 0
        {
            result.file_appeared = true;
            if let Ok(text) = fs::read_to_string(path) {
                result.saw_diagnostics_flush = text.contains("\"lifecycle\":\"diagnostics-flush\"");
            }
            if result.saw_diagnostics_flush {
                break;
            }
        }
        if started.elapsed() >= Duration::from_millis(FLUSH_POLL_TIMEOUT_MS) {
            result.timed_out = true;
            break;
        }
        thread::sleep(Duration::from_millis(FLUSH_POLL_INTERVAL_MS));
    }
    result.waited_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    result
}

#[derive(Clone, Debug, Serialize)]
struct EventFileObservation {
    file_missing_after_wait: bool,
    empty_or_unparseable_as_cpal_events: bool,
    origin: String,
    byte_len: u64,
    line_count: u64,
    parse_error_count: u64,
    placeholder_written_by_test: bool,
    flush_wait: FlushWait,
}

fn read_cpal_events(path: &Path, flush_wait: FlushWait) -> (Vec<Value>, EventFileObservation) {
    let mut observation = EventFileObservation {
        file_missing_after_wait: false,
        empty_or_unparseable_as_cpal_events: false,
        origin: "cpal-run-thread".to_owned(),
        byte_len: 0,
        line_count: 0,
        parse_error_count: 0,
        placeholder_written_by_test: false,
        flush_wait,
    };
    let Ok(text) = fs::read_to_string(path) else {
        observation.file_missing_after_wait = true;
        observation.empty_or_unparseable_as_cpal_events = true;
        "cpal-output-missing".clone_into(&mut observation.origin);
        if fs::write(path, "").is_ok() {
            observation.placeholder_written_by_test = true;
            "test-empty-placeholder-cpal-output-missing".clone_into(&mut observation.origin);
        }
        return (Vec::new(), observation);
    };
    observation.byte_len = u64::try_from(text.len()).unwrap_or(u64::MAX);
    let mut events = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        observation.line_count += 1;
        match serde_json::from_str::<Value>(line) {
            Ok(event) => events.push(event),
            Err(_) => observation.parse_error_count += 1,
        }
    }
    if events.is_empty() {
        observation.empty_or_unparseable_as_cpal_events = true;
    }
    (events, observation)
}

struct DiagnosticsDir {
    path: PathBuf,
    set_by_test: bool,
}

#[expect(unsafe_code)]
fn ensure_diagnostics_dir() -> Result<DiagnosticsDir, String> {
    if let Some(path) = env::var_os(DIAGNOSTICS_ENV) {
        let path = PathBuf::from(path);
        fs::create_dir_all(&path)
            .map_err(|error| format!("diagnostics dir creation failed: {error}"))?;
        return Ok(DiagnosticsDir {
            path,
            set_by_test: false,
        });
    }
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "cpal-rf1118-diagnostics-{}-{unique}",
        process::id()
    ));
    fs::create_dir_all(&path)
        .map_err(|error| format!("diagnostics dir creation failed: {error}"))?;
    // SAFETY: ignored probe の先頭で、本テストが audio/control worker を生成する前に
    // 一度だけ設定する。標準 test harness の並行実行を完全には制御できないため、
    // この probe は単一テスト指定の manual lane で実行する運用前提とする。
    unsafe {
        env::set_var(DIAGNOSTICS_ENV, path.as_os_str());
    }
    Ok(DiagnosticsDir {
        path,
        set_by_test: true,
    })
}

#[derive(Clone, Debug)]
struct CaseRun {
    events: Vec<Value>,
    event_file: EventFileObservation,
    adapter_events: Vec<AdapterTimestampEvent>,
    adapter_log_overflow: u64,
    adapter_callback_count: u64,
    adapter_supplied_frames: u64,
    facts: Value,
    execution_error: Option<String>,
    unsupported_reason: Option<String>,
    not_run_reason: Option<String>,
}

fn endpoint_facts(endpoint: &EndpointCandidate) -> Value {
    json!({
        "host_name": endpoint.host_name,
        "endpoint_name": endpoint.name,
        "endpoint_id": endpoint.id,
        "endpoint_selection": EndpointSelectionPolicy::from_env().description(),
        "endpoint_selection_caveat": "name match is a selection criterion, not proof of provisioning",
        "default_output_format": endpoint.default_format_debug,
        "default_output_format_error": endpoint.default_format_error,
        "supported_output_range_count": endpoint.supported_range_count,
        "supported_output_query_error": endpoint.supported_query_error,
    })
}

fn run_stream_case(
    spec: CpalCaseSpec,
    endpoint: &EndpointCandidate,
    diagnostics_dir: &Path,
) -> CaseRun {
    let (events_path, _) = artifact_paths(spec.label);
    let _ = fs::remove_file(&events_path);
    let mut facts = endpoint_facts(endpoint);
    let mut execution_error = None;
    let mut unsupported_reason = None;
    let mut probe = None;
    let mut stream_open_attempted = false;

    if let Err(error) = write_current_case(diagnostics_dir, spec, &events_path) {
        execution_error = Some(error);
    } else {
        stream_open_attempted = true;
        let adapter_probe = Arc::new(AdapterProbe::new());
        probe = Some(Arc::clone(&adapter_probe));
        let config = OutputStreamConfig {
            format: fixed_format(),
            buffer_size: BufferSize::Fixed(REQUESTED_FRAMES),
        };
        match endpoint.device.open_output_stream(
            &config,
            output_data_callback(Arc::clone(&adapter_probe)),
            output_error_callback(Arc::clone(&adapter_probe)),
        ) {
            Ok(stream) => {
                facts["stream_opened"] = json!(true);
                facts["stream_format"] = json!(format!("{:?}", stream.format()));
                facts["stream_buffer_size"] = json!(stream.buffer_size().map_or_else(
                    |error| format!("query failed: {error}"),
                    |size| format!("{size:?}")
                ));
                facts["stream_clock_domain"] = json!(format!("{:?}", stream.clock_domain()));
                let start_error = match stream.start() {
                    Ok(()) => {
                        thread::sleep(Duration::from_millis(OBSERVATION_MS));
                        None
                    }
                    Err(error) => Some(format!("stream start failed: {error}")),
                };
                let stop_error = stream
                    .stop()
                    .err()
                    .map(|error| format!("stream stop failed: {error}"));
                facts["start_error"] = json!(start_error);
                facts["stop_error"] = json!(stop_error);
                let stream_error = facts["start_error"]
                    .as_str()
                    .or_else(|| facts["stop_error"].as_str())
                    .map(str::to_owned);
                if execution_error.is_none() {
                    execution_error = stream_error;
                }
                drop(stream);
            }
            Err(error) => {
                let message = format!("output open failed: {error}");
                facts["open_error"] = json!(message);
                if matches!(
                    error,
                    DeviceError::Unsupported | DeviceError::UnsupportedConfig
                ) {
                    unsupported_reason = Some(message);
                } else {
                    execution_error = Some(message);
                }
            }
        }
    }

    // open 失敗でも CPAL run thread 側で診断 flush が遅れて現れる可能性を
    // 欠測と区別するため、properties 作成後に open を試した case は常に bounded wait する。
    let flush_wait = if stream_open_attempted {
        wait_for_events_file(&events_path)
    } else {
        FlushWait::default()
    };
    let (events, event_file) = read_cpal_events(&events_path, flush_wait);
    let probe = probe.unwrap_or_else(|| Arc::new(AdapterProbe::new()));
    let adapter_events = probe.log.events();
    facts["adapter_error_counts"] = probe.error_summary();
    facts["execution_error"] = json!(execution_error);
    facts["unsupported_reason"] = json!(unsupported_reason);
    let execution_error_text = facts["execution_error"].as_str().map(str::to_owned);
    let unsupported_reason_text = facts["unsupported_reason"].as_str().map(str::to_owned);

    CaseRun {
        events,
        event_file,
        adapter_events,
        adapter_log_overflow: probe.log.overflow_count(),
        adapter_callback_count: probe.callbacks.load(Ordering::Relaxed),
        adapter_supplied_frames: probe.supplied_frames.load(Ordering::Relaxed),
        facts,
        execution_error: execution_error_text,
        unsupported_reason: unsupported_reason_text,
        not_run_reason: None,
    }
}

fn not_run_case(spec: CpalCaseSpec, diagnostics_dir: &Path, reason: &str) -> CaseRun {
    let (events_path, _) = artifact_paths(spec.label);
    let _ = fs::remove_file(&events_path);
    let mut facts = json!({
        "endpoint_selection": "not established",
        "not_run_reason": reason,
        "execution_error": null,
        "unsupported_reason": null,
    });
    if let Err(error) = write_current_case(diagnostics_dir, spec, &events_path) {
        facts["properties_error"] = json!(error);
    }
    let (events, event_file) = read_cpal_events(&events_path, FlushWait::default());
    CaseRun {
        events,
        event_file,
        adapter_events: Vec::new(),
        adapter_log_overflow: 0,
        adapter_callback_count: 0,
        adapter_supplied_frames: 0,
        facts,
        execution_error: None,
        unsupported_reason: None,
        not_run_reason: Some(reason.to_owned()),
    }
}

fn json_u64(event: &Value, key: &str) -> Option<u64> {
    event.get(key).and_then(Value::as_u64)
}

fn json_str<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    event.get(key).and_then(Value::as_str)
}

#[derive(Clone, Debug, Default)]
struct CpalSample {
    seq: u64,
    process_ordinal: u64,
    wake_index: u64,
    host_qpc_before: Option<u64>,
    host_qpc_frequency: Option<u64>,
    requested_frames: Option<u64>,
    available_frames: Option<u64>,
    stream_position_frames: Option<u64>,
    stream_position_qpc_100ns: Option<u64>,
    device_position_frames: Option<u64>,
    callback_timestamp_nanoseconds: Option<u64>,
    playback_timestamp_nanoseconds: Option<u64>,
    frames_written_before: Option<u64>,
    frames_written_after: Option<u64>,
}

fn extract_cpal_sample(event: &Value) -> Option<CpalSample> {
    if json_str(event, "kind") != Some("output_callback") {
        return None;
    }
    let host_qpc_before = json_u64(event, "host_qpc_before")
        .or_else(|| json_u64(event, "get_buffer_host_qpc_before"));
    let host_qpc_frequency = json_u64(event, "host_qpc_frequency")
        .or_else(|| json_u64(event, "get_buffer_host_qpc_frequency"));
    Some(CpalSample {
        seq: json_u64(event, "seq")?,
        process_ordinal: json_u64(event, "process_ordinal")?,
        wake_index: json_u64(event, "wake_index")?,
        host_qpc_before,
        host_qpc_frequency,
        requested_frames: json_u64(event, "requested_frames"),
        available_frames: json_u64(event, "available_frames"),
        stream_position_frames: json_u64(event, "stream_position_frames"),
        stream_position_qpc_100ns: json_u64(event, "stream_position_qpc_100ns"),
        device_position_frames: json_u64(event, "device_position_frames"),
        callback_timestamp_nanoseconds: json_u64(event, "callback_timestamp_nanoseconds"),
        playback_timestamp_nanoseconds: json_u64(event, "playback_timestamp_nanoseconds"),
        frames_written_before: json_u64(event, "frames_written_before"),
        frames_written_after: json_u64(event, "frames_written_after"),
    })
}

#[derive(Clone, Debug, Default, Serialize)]
struct MetricRegression {
    regressions: u64,
    observed_pairs: u64,
    missing_samples: u64,
    first_regression_ordinal: Option<u64>,
}

fn cpal_metric_regressions(
    samples: &[CpalSample],
    extract: impl Fn(&CpalSample) -> Option<i128>,
) -> MetricRegression {
    let mut result = MetricRegression::default();
    let mut previous: Option<i128> = None;
    for sample in samples {
        let Some(value) = extract(sample) else {
            result.missing_samples += 1;
            previous = None;
            continue;
        };
        if let Some(before) = previous {
            result.observed_pairs += 1;
            if value < before {
                result.regressions += 1;
                if result.first_regression_ordinal.is_none() {
                    result.first_regression_ordinal = Some(sample.process_ordinal);
                }
            }
        }
        previous = Some(value);
    }
    result
}

fn adapter_metric_regressions(
    samples: &[AdapterTimestampEvent],
    extract: impl Fn(&AdapterTimestampEvent) -> Option<i64>,
) -> MetricRegression {
    let mut result = MetricRegression::default();
    let mut previous: Option<i64> = None;
    for sample in samples {
        let Some(value) = extract(sample) else {
            result.missing_samples += 1;
            previous = None;
            continue;
        };
        if let Some(before) = previous {
            result.observed_pairs += 1;
            if value < before {
                result.regressions += 1;
                if result.first_regression_ordinal.is_none() {
                    result.first_regression_ordinal = Some(sample.callback_index);
                }
            }
        }
        previous = Some(value);
    }
    result
}

#[derive(Clone, Debug, Default, Serialize)]
struct SupplyFrameCorrelation {
    cpal_output_callbacks: u64,
    cpal_write_windows: u64,
    cpal_callbacks_without_write_bounds: u64,
    invalid_or_empty_write_windows: u64,
    complete_adapter_matches: u64,
    frame_count_mismatches: u64,
    missing_adapter_callback_windows: u64,
    adapter_cursor_mismatches: u64,
    unconsumed_adapter_callbacks: u64,
    first_mismatch_process_ordinal: Option<u64>,
    first_mismatch_adapter_callback_index: Option<u64>,
}

fn correlate_adapter_supply_frames(
    samples: &[CpalSample],
    adapter_events: &[AdapterTimestampEvent],
) -> SupplyFrameCorrelation {
    let mut result = SupplyFrameCorrelation {
        cpal_output_callbacks: samples.len() as u64,
        ..SupplyFrameCorrelation::default()
    };
    let mut adapter_index = 0_usize;
    for sample in samples {
        let (Some(before), Some(after)) =
            (sample.frames_written_before, sample.frames_written_after)
        else {
            result.cpal_callbacks_without_write_bounds += 1;
            continue;
        };
        result.cpal_write_windows += 1;
        if after <= before {
            result.invalid_or_empty_write_windows += 1;
            continue;
        }

        let first_adapter_index = adapter_index;
        let mut cursor = before;
        let mut missing_adapter = false;
        let mut cursor_mismatch = false;
        let mut zero_length_adapter_callback = false;
        while cursor < after {
            let Some(event) = adapter_events.get(adapter_index) else {
                missing_adapter = true;
                break;
            };
            if event.supply_frame_cursor != cursor {
                cursor_mismatch = true;
            }
            if event.frames == 0 {
                zero_length_adapter_callback = true;
                adapter_index += 1;
                break;
            }
            cursor = cursor.saturating_add(event.frames);
            adapter_index += 1;
        }

        let frames_match = cursor == after && !zero_length_adapter_callback;
        if missing_adapter {
            result.missing_adapter_callback_windows += 1;
        }
        if cursor_mismatch {
            result.adapter_cursor_mismatches += 1;
        }
        if frames_match && !missing_adapter && !cursor_mismatch {
            result.complete_adapter_matches += 1;
        } else {
            if !frames_match {
                result.frame_count_mismatches += 1;
            }
            if result.first_mismatch_process_ordinal.is_none() {
                result.first_mismatch_process_ordinal = Some(sample.process_ordinal);
                result.first_mismatch_adapter_callback_index = adapter_events
                    .get(first_adapter_index)
                    .map(|event| event.callback_index);
            }
        }
    }
    result.unconsumed_adapter_callbacks = adapter_events.len().saturating_sub(adapter_index) as u64;
    result
}

fn signed_delta(current: u64, previous: u64) -> i64 {
    current.wrapping_sub(previous).cast_signed()
}

fn signed_delta_i64(current: i64, previous: i64) -> i64 {
    current
        .checked_sub(previous)
        .unwrap_or(if current >= previous {
            i64::MAX
        } else {
            i64::MIN
        })
}

fn ticks_to_ns(delta: i64, frequency: u64) -> i64 {
    if frequency == 0 {
        return 0;
    }
    i64::try_from((i128::from(delta) * 1_000_000_000_i128) / i128::from(frequency))
        .unwrap_or(if delta < 0 { i64::MIN } else { i64::MAX })
}

fn clamp_i128(value: i128) -> i64 {
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}

#[derive(Clone, Debug, Serialize)]
struct ModelResidual {
    burst_chunk_index: u64,
    next_chunk_index: u64,
    b_ns: i64,
    d_ns: i64,
    p_ns: i64,
    predicted_ns: i64,
    actual_ns: i64,
    residual_ns: i64,
}

fn median_u64(mut values: Vec<u64>) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    values.get(values.len() / 2).copied()
}

fn host_delta_ns(current: &CpalSample, previous: &CpalSample) -> Option<i64> {
    let current_qpc = current.host_qpc_before?;
    let previous_qpc = previous.host_qpc_before?;
    let frequency = current.host_qpc_frequency.or(previous.host_qpc_frequency)?;
    if frequency == 0 {
        return None;
    }
    Some(ticks_to_ns(
        signed_delta(current_qpc, previous_qpc),
        frequency,
    ))
}

fn raw_qpc_delta_ns(current: &CpalSample, previous: &CpalSample) -> Option<i128> {
    Some(
        i128::from(current.stream_position_qpc_100ns?) * 100
            - i128::from(previous.stream_position_qpc_100ns?) * 100,
    )
}

#[derive(Clone, Debug, Default)]
struct CpalAnalysisParts {
    samples: Vec<CpalSample>,
    raw_qpc: MetricRegression,
    stream_position: MetricRegression,
    device_position: MetricRegression,
    callback_timestamp: MetricRegression,
    playback_timestamp: MetricRegression,
    wait_error_count: u64,
    initial_delay_injected: bool,
    initial_delay_actual_us: Option<u64>,
    post_burst_delay_injected: bool,
    post_burst_delay_actual_us: Option<u64>,
    surrogate_baseline_requested_frames: Option<u64>,
    surrogate_threshold_frames: Option<u64>,
    surrogate_catchup_write_count: u64,
    non_burst_raw_qpc_regressions: u64,
    trigger_conditional_raw_qpc_regressions: u64,
    model_residuals: Vec<ModelResidual>,
    event_overflow_count: u64,
    output_callback_error_count: u64,
    command_error_count: u64,
    clock2_availability: Option<String>,
}

fn delay_facts(events: &[Value]) -> (bool, Option<u64>, bool, Option<u64>) {
    let mut initial = false;
    let mut initial_actual = None;
    let mut post = false;
    let mut post_actual = None;
    for event in events {
        if json_str(event, "kind") != Some("delay") {
            continue;
        }
        match json_str(event, "delay_kind") {
            Some("initial") => {
                initial = true;
                initial_actual = json_u64(event, "actual_delay_us");
            }
            Some("post_burst") => {
                post = true;
                post_actual = json_u64(event, "actual_delay_us");
            }
            _ => {}
        }
    }
    (initial, initial_actual, post, post_actual)
}

#[expect(clippy::too_many_lines)]
fn analyze_cpal_events(events: &[Value], spec: CpalCaseSpec) -> CpalAnalysisParts {
    let mut samples = events
        .iter()
        .filter_map(extract_cpal_sample)
        .collect::<Vec<_>>();
    samples.sort_by_key(|sample| sample.seq);
    let raw_qpc = cpal_metric_regressions(&samples, |sample| {
        sample
            .stream_position_qpc_100ns
            .map(|value| i128::from(value) * 100)
    });
    let stream_position = cpal_metric_regressions(&samples, |sample| {
        sample.stream_position_frames.map(i128::from)
    });
    let device_position = cpal_metric_regressions(&samples, |sample| {
        sample.device_position_frames.map(i128::from)
    });
    let callback_timestamp = cpal_metric_regressions(&samples, |sample| {
        sample.callback_timestamp_nanoseconds.map(i128::from)
    });
    let playback_timestamp = cpal_metric_regressions(&samples, |sample| {
        sample.playback_timestamp_nanoseconds.map(i128::from)
    });
    let wait_error_count = events
        .iter()
        .filter(|event| {
            json_str(event, "kind") == Some("wait")
                && json_str(event, "wait_result") != Some("signaled")
        })
        .count() as u64;
    let event_overflow_count = events
        .iter()
        .filter(|event| json_str(event, "kind") == Some("diagnostics-overflow"))
        .filter_map(|event| json_u64(event, "overflow_count"))
        .max()
        .unwrap_or(0);
    let output_callback_error_count = events
        .iter()
        .filter(|event| {
            json_str(event, "kind") == Some("output_callback")
                && json_str(event, "outcome") == Some("error")
        })
        .count() as u64;
    let command_error_count = events
        .iter()
        .filter(|event| {
            json_str(event, "kind") == Some("command") && json_str(event, "status") != Some("ok")
        })
        .count() as u64;
    let clock2_availability = events
        .iter()
        .find(|event| json_str(event, "kind") == Some("clock2_availability"))
        .and_then(|event| json_str(event, "availability"))
        .map(str::to_owned);
    let (
        initial_delay_injected,
        initial_delay_actual_us,
        post_burst_delay_injected,
        post_burst_delay_actual_us,
    ) = delay_facts(events);

    let mut baseline_values = samples
        .iter()
        .filter(|sample| sample.wake_index >= 8 && sample.wake_index < spec.injection_wake_index)
        .filter_map(|sample| sample.requested_frames)
        .collect::<Vec<_>>();
    if baseline_values.len() < 4 {
        baseline_values = samples
            .iter()
            .filter(|sample| sample.wake_index < spec.injection_wake_index)
            .filter_map(|sample| sample.requested_frames)
            .collect();
    }
    let baseline = median_u64(baseline_values);
    let threshold = baseline.map(|value| value.saturating_add((value / 2).max(1)));
    let mut spike_indices = vec![false; samples.len()];
    let mut spike_count = 0_u64;
    if let Some(threshold) = threshold {
        for (index, sample) in samples.iter().enumerate() {
            let observed_frames = sample.requested_frames.or(sample.available_frames);
            let spike = sample.wake_index >= spec.injection_wake_index
                && observed_frames.is_some_and(|frames| frames > threshold);
            spike_indices[index] = spike;
            spike_count += u64::from(spike);
        }
    }

    let mut raw_flags = vec![false; samples.len()];
    for (index, flag) in raw_flags.iter_mut().enumerate().skip(1) {
        *flag =
            raw_qpc_delta_ns(&samples[index], &samples[index - 1]).is_some_and(|delta| delta < 0);
    }
    let mut non_burst = 0_u64;
    let mut conditional = 0_u64;
    for (index, regression) in raw_flags.iter().enumerate().skip(1) {
        if !regression {
            continue;
        }
        if spike_indices.get(index - 1) == Some(&true) && spike_indices.get(index) == Some(&false) {
            conditional += 1;
        }
        if spike_indices.get(index) != Some(&true) && spike_indices.get(index - 1) != Some(&true) {
            non_burst += 1;
        }
    }

    let mut residuals = Vec::new();
    for (index, is_spike) in spike_indices.iter().copied().enumerate() {
        if !is_spike
            || index == 0
            || index + 1 >= samples.len()
            || residuals.len() >= MODEL_RESIDUAL_LIMIT
        {
            continue;
        }
        let previous = &samples[index - 1];
        let burst = &samples[index];
        let next = &samples[index + 1];
        let (Some(b_ns), Some(d_ns), Some(p), Some(actual)) = (
            host_delta_ns(burst, previous),
            host_delta_ns(next, burst),
            raw_qpc_delta_ns(burst, previous),
            raw_qpc_delta_ns(next, burst),
        ) else {
            continue;
        };
        let p_ns = clamp_i128(p);
        let actual_ns = clamp_i128(actual);
        let predicted_ns = clamp_i128(i128::from(b_ns) + i128::from(d_ns) - i128::from(p_ns));
        residuals.push(ModelResidual {
            burst_chunk_index: burst.process_ordinal,
            next_chunk_index: next.process_ordinal,
            b_ns,
            d_ns,
            p_ns,
            predicted_ns,
            actual_ns,
            residual_ns: clamp_i128(i128::from(actual_ns) - i128::from(predicted_ns)),
        });
    }

    CpalAnalysisParts {
        samples,
        raw_qpc,
        stream_position,
        device_position,
        callback_timestamp,
        playback_timestamp,
        wait_error_count,
        initial_delay_injected,
        initial_delay_actual_us,
        post_burst_delay_injected,
        post_burst_delay_actual_us,
        surrogate_baseline_requested_frames: baseline,
        surrogate_threshold_frames: threshold,
        surrogate_catchup_write_count: spike_count,
        non_burst_raw_qpc_regressions: non_burst,
        trigger_conditional_raw_qpc_regressions: conditional,
        model_residuals: residuals,
        event_overflow_count,
        output_callback_error_count,
        command_error_count,
        clock2_availability,
    }
}

#[derive(Clone, Debug, Default)]
struct AdapterAnalysisParts {
    callback_timestamp: MetricRegression,
    playback_timestamp: MetricRegression,
    playback_none_count: u64,
    burst_chunk_count: u64,
    model_residuals: Vec<ModelResidual>,
}

fn analyze_adapter_events(events: &[AdapterTimestampEvent]) -> AdapterAnalysisParts {
    let callback_timestamp = adapter_metric_regressions(events, |sample| Some(sample.callback_ns));
    let playback_timestamp = adapter_metric_regressions(events, |sample| sample.playback_ns);
    let playback_none_count = events
        .iter()
        .filter(|event| event.playback_ns.is_none())
        .count() as u64;
    let mut burst_flags = vec![false; events.len()];
    let mut burst_count = 0_u64;
    for index in 1..events.len() {
        let host_delta = signed_delta(
            events[index].host_monotonic_ns,
            events[index - 1].host_monotonic_ns,
        );
        if (0..BURST_INTERVAL_NS).contains(&host_delta) {
            burst_flags[index] = true;
            burst_count += 1;
        }
    }

    let mut residuals = Vec::new();
    let mut last_burst: Option<(usize, i64, i64)> = None;
    let mut recent_burst = false;
    for index in 1..events.len() {
        let current = events[index];
        let previous = events[index - 1];
        let host_delta = signed_delta(current.host_monotonic_ns, previous.host_monotonic_ns);
        let callback_delta = signed_delta_i64(current.callback_ns, previous.callback_ns);
        let is_burst = burst_flags[index];
        if is_burst {
            last_burst = Some((index, host_delta, callback_delta));
        } else if recent_burst
            && let Some((burst_index, b_ns, p_ns)) = last_burst
            && residuals.len() < MODEL_RESIDUAL_LIMIT
        {
            let d_ns = host_delta;
            let actual_ns = callback_delta;
            let predicted_ns = clamp_i128(i128::from(b_ns) + i128::from(d_ns) - i128::from(p_ns));
            residuals.push(ModelResidual {
                burst_chunk_index: events[burst_index].callback_index,
                next_chunk_index: current.callback_index,
                b_ns,
                d_ns,
                p_ns,
                predicted_ns,
                actual_ns,
                residual_ns: clamp_i128(i128::from(actual_ns) - i128::from(predicted_ns)),
            });
        }
        recent_burst = is_burst;
    }

    AdapterAnalysisParts {
        callback_timestamp,
        playback_timestamp,
        playback_none_count,
        burst_chunk_count: burst_count,
        model_residuals: residuals,
    }
}

fn base_limitations() -> Vec<String> {
    vec![
        "CPAL の注入は audio-event wake 後、CPAL 自身の run loop 内で padding/GetBuffer/timestamp 処理へ入る前に行われる。native probe の write loop 先頭注入とも、個々の write syscall 直前注入とも同一ではない。".to_owned(),
        "CPAL/WASAPI は 1 wake につき利用可能全 frames を 1 回の GetBuffer/ReleaseBuffer で処理する。native probe の同一 wakeup 複数 write chunk series は CPAL raw event には存在しない。".to_owned(),
        "adapter は大きな CPAL callback を最大 480 frames の consumer callback へ分割する。adapter burst は host 時刻が近接した分割 callback を使う surrogate であり、native の複数 GetBuffer burst と同一機構ではない。".to_owned(),
        "R04 は test-spec に従い 25 ms 遅延を固定し、native の write phase offset の代わりに injection_wake_index を 32〜35 へ変える。native R04 の位相掃引との厳密な一対一比較ではない。".to_owned(),
        "post-burst delay は initial delay に続く最初の CPAL process 完了直後に入る。native probe の複数 chunk drain における burst 完了後注入とは機構が異なる。".to_owned(),
        "異なる API/層の timestamp は順次観測であり、同一 host instant の atomic snapshot ではない。NoTrigger は仮説反証ではなく、Unsupported は観測不能を意味する。".to_owned(),
    ]
}

fn determine_verdict(
    run: &CaseRun,
    cpal: &CpalAnalysisParts,
    analysis_trigger: TriggerStatus,
) -> (CaseVerdict, Vec<String>) {
    let mut reasons = Vec::new();
    if let Some(reason) = &run.not_run_reason {
        reasons.push(reason.clone());
        return (CaseVerdict::NotRun, reasons);
    }
    if let Some(reason) = &run.unsupported_reason {
        reasons.push(reason.clone());
        return (CaseVerdict::Unsupported, reasons);
    }
    if let Some(error) = &run.execution_error {
        reasons.push(error.clone());
        return (CaseVerdict::Fail, reasons);
    }
    if run.event_file.file_missing_after_wait {
        reasons.push(
            "CPAL diagnostics JSONL did not appear before the bounded flush timeout".to_owned(),
        );
    }
    if !run.event_file.file_missing_after_wait && !run.event_file.flush_wait.saw_diagnostics_flush {
        reasons.push(
            "CPAL diagnostics flush lifecycle event was not observed within the bounded wait"
                .to_owned(),
        );
    }
    if run.event_file.parse_error_count > 0 {
        reasons.push(format!(
            "CPAL diagnostics JSONL parse errors: {}",
            run.event_file.parse_error_count
        ));
    }
    if cpal.samples.is_empty() {
        reasons.push("CPAL output_callback events are absent".to_owned());
    }
    if run.adapter_events.is_empty() {
        reasons.push("adapter-level output callback events are absent".to_owned());
    }
    if cpal.event_overflow_count > 0 {
        reasons.push(format!(
            "CPAL diagnostics event buffer overflowed: {}",
            cpal.event_overflow_count
        ));
    }
    if run.adapter_log_overflow > 0 {
        reasons.push(format!(
            "adapter timestamp log overflowed: {}",
            run.adapter_log_overflow
        ));
    }
    if !reasons.is_empty() {
        return (CaseVerdict::Unsupported, reasons);
    }
    if cpal.output_callback_error_count > 0 || cpal.command_error_count > 0 {
        reasons.push(format!(
            "CPAL stream processing errors: output_callbacks={}, commands={}",
            cpal.output_callback_error_count, cpal.command_error_count
        ));
        return (CaseVerdict::Fail, reasons);
    }
    if analysis_trigger == TriggerStatus::Unsupported {
        reasons.push("trigger classification inputs are insufficient".to_owned());
        return (CaseVerdict::Unsupported, reasons);
    }
    (CaseVerdict::Pass, reasons)
}

#[expect(clippy::too_many_lines)]
fn write_case_artifacts(
    spec: CpalCaseSpec,
    run: &CaseRun,
    diagnostics_dir: &Path,
    diagnostics_set_by_test: bool,
) -> (PathBuf, PathBuf, CaseVerdict) {
    let cpal = analyze_cpal_events(&run.events, spec);
    let adapter = analyze_adapter_events(&run.adapter_events);
    let supply_correlation = correlate_adapter_supply_frames(&cpal.samples, &run.adapter_events);
    let trigger_generated = cpal.surrogate_catchup_write_count > 0 || adapter.burst_chunk_count > 0;
    let trigger_status = if cpal.samples.len() < 2 || run.adapter_events.len() < 2 {
        TriggerStatus::Unsupported
    } else if trigger_generated {
        TriggerStatus::Burst
    } else {
        TriggerStatus::NoTrigger
    };
    let mut trigger_basis = Vec::new();
    if cpal.surrogate_catchup_write_count > 0 {
        trigger_basis.push("cpal-catchup-frame-spike");
    }
    if adapter.burst_chunk_count > 0 {
        trigger_basis.push("adapter-close-callback-chunks");
    }
    let (verdict, verdict_reasons) = determine_verdict(run, &cpal, trigger_status);
    let mut limitations = base_limitations();
    if run.event_file.file_missing_after_wait {
        limitations.push(
            "この case では CPAL JSONL が得られず、artifact は空の placeholder である。欠測を正常な空系列として扱わない。".to_owned(),
        );
    }
    if run.adapter_log_overflow > 0 {
        limitations.push(format!(
            "adapter timestamp log が {} 件 overflow した。欠測を正常扱いしない。",
            run.adapter_log_overflow
        ));
    }

    let first_regression = cpal.raw_qpc.first_regression_ordinal;
    let analysis = json!({
        "output_callback_events": cpal.samples.len(),
        "adapter_callback_events": run.adapter_events.len(),
        "wait_error_count": cpal.wait_error_count,
        "cpal_event_overflow_count": cpal.event_overflow_count,
        "cpal_output_callback_error_count": cpal.output_callback_error_count,
        "cpal_command_error_count": cpal.command_error_count,
        "iaudioclock2_availability": cpal.clock2_availability,
        "burst_chunk_count": adapter.burst_chunk_count,
        "raw_qpc_regressions": cpal.raw_qpc.regressions,
        "stream_position_regressions": cpal.stream_position.regressions,
        "device_position_regressions": cpal.device_position.regressions,
        "callback_timestamp_regressions": cpal.callback_timestamp.regressions,
        "playback_timestamp_regressions": cpal.playback_timestamp.regressions,
        "adapter_callback_timestamp_regressions": adapter.callback_timestamp.regressions,
        "adapter_playback_timestamp_regressions": adapter.playback_timestamp.regressions,
        "non_burst_raw_qpc_regressions": cpal.non_burst_raw_qpc_regressions,
        "trigger_conditional_raw_qpc_regressions": cpal.trigger_conditional_raw_qpc_regressions,
        "first_regression_callback_ordinal": first_regression,
        "trigger_status": trigger_status,
        "trigger_generated": trigger_generated,
        "trigger_basis": trigger_basis,
        "native_exact_trigger_status": "Unsupported",
        "native_exact_trigger_reason": "CPAL は 1 wake 1 GetBuffer であり、native の write-in-wakeup chunk pair を直接観測できない",
        "surrogate_catchup_write_count": cpal.surrogate_catchup_write_count,
        "surrogate_baseline_requested_frames": cpal.surrogate_baseline_requested_frames,
        "surrogate_threshold_frames": cpal.surrogate_threshold_frames,
        "initial_delay_injected": cpal.initial_delay_injected,
        "initial_delay_actual_us": cpal.initial_delay_actual_us,
        "post_burst_delay_injected": cpal.post_burst_delay_injected,
        "post_burst_delay_actual_us": cpal.post_burst_delay_actual_us,
        "metric_coverage": {
            "raw_qpc": cpal.raw_qpc,
            "stream_position": cpal.stream_position,
            "device_position": cpal.device_position,
            "callback_timestamp": cpal.callback_timestamp,
            "playback_timestamp": cpal.playback_timestamp,
            "adapter_callback_timestamp": adapter.callback_timestamp,
            "adapter_playback_timestamp": adapter.playback_timestamp,
        },
        "cpal_model_residuals": cpal.model_residuals,
        "adapter_model_residuals": adapter.model_residuals,
        "adapter_playback_none_count": adapter.playback_none_count,
    });

    let (events_path, summary_path) = artifact_paths(spec.label);
    let summary = json!({
        "schema": "rf1118-cpal-wasapi-case-summary/v1",
        "case_id": CASE_ID,
        "case_label": spec.label,
        "family": spec.family,
        "iteration": spec.iteration,
        "fixed_conditions": {
            "sample_rate": SAMPLE_RATE,
            "channels": CHANNELS,
            "format": "f32",
            "requested_buffer_frames": REQUESTED_FRAMES,
            "observation_ms": OBSERVATION_MS,
            "default_injection_wake_index": DEFAULT_INJECTION_WAKE_INDEX,
            "cpal_event_capacity": CPAL_EVENT_CAPACITY,
            "adapter_event_capacity": ADAPTER_LOG_CAPACITY,
            "burst_interval_threshold_ns": BURST_INTERVAL_NS,
            "drain_policy": "CPAL は 1 wake で利用可能全 frames を 1 GetBuffer/ReleaseBuffer し、adapter は consumer callback を最大 requested frames ごとの chunk へ分割する",
            "surrogate_trigger_policy": "wake 8〜injection 直前の requested_frames 中央値 baseline に対し、injection 以降で baseline の 1.5 倍超を catch-up spike とみなす。startup burst は除外する",
        },
        "requested_delay_us": spec.initial_delay_us,
        "post_burst_requested_delay_us": spec.post_burst_delay_us,
        "native_phase_offset_reference_us": spec.native_phase_offset_us,
        "cpal_phase_mechanism": "R04 varies injection_wake_index; it does not reproduce the native write-phase/additive-delay mechanism",
        "injection_wake_index": spec.injection_wake_index,
        "diagnostics": {
            "dir": diagnostics_dir.display().to_string(),
            "env_var": DIAGNOSTICS_ENV,
            "env_set_by_test": diagnostics_set_by_test,
        },
        "facts": run.facts,
        "cpal_events": {
            "path": events_path.display().to_string(),
            "event_count": run.events.len(),
            "bounded_capacity": CPAL_EVENT_CAPACITY,
            "overflow_count": cpal.event_overflow_count,
            "file": run.event_file,
        },
        "adapter_log": {
            "event_count": run.adapter_events.len(),
            "capacity": ADAPTER_LOG_CAPACITY,
            "overflow_count": run.adapter_log_overflow,
            "callback_count": run.adapter_callback_count,
            "supplied_frames": run.adapter_supplied_frames,
            "time_fields": "callback_ns/playback_ns are adapter MediaTime values; host_monotonic_ns is relative to AdapterProbe creation and only deltas are meaningful; supply_frame_cursor is the cumulative frame cursor before this callback",
            "events": run.adapter_events,
        },
        "analysis": analysis,
        "cpal_raw_comparison": {
            "status": verdict.as_str(),
            "same_stream": true,
            "adapter_open_path": "ruviform-audio-device Device::open_output_stream",
            "raw_event_source": "vendor/cpal-0.18.2 rf1118-diagnostics",
            "adapter_callback_timestamp_regressions": adapter.callback_timestamp.regressions,
            "adapter_playback_timestamp_regressions": adapter.playback_timestamp.regressions,
            "cpal_callback_timestamp_regressions": cpal.callback_timestamp.regressions,
            "cpal_playback_timestamp_regressions": cpal.playback_timestamp.regressions,
            "supply_frame_correlation": supply_correlation,
            "supply_frame_correlation_policy": "CPAL frames_written_before/after windows are matched in order against adapter supply_frame_cursor + frames partitions; mismatches are explicit evidence, not zero-filled",
        },
        "comparison_leg": comparison_leg_record(),
        "upstream_sysvad_comparison": {
            "status": "NotRun",
            "reason": "case artifact 生成時点では RVF/upstream comparison 未集約。comparison verdict は workflow/controller の集約 artifact が所有する。",
        },
        "deferred_or_not_run": {
            "r05_r07": {
                "status": "Deferred",
                "reason": "R05〜R07 は後続 slice の case family",
            },
            "cause_layer_determination": {
                "status": "Deferred",
                "reason": "raw CPAL evidence 収集後に後続 slice で判定する",
            },
            "production_fix": {
                "status": "NotRun",
                "reason": "production timestamp/CPAL/consumer oracle の修正は本 slice の非目標",
            },
            "issue_close": {
                "status": "Deferred",
                "reason": "rf#1118 close 判定は後続 evidence と upstream comparison を待つ",
            },
        },
        "verdict": {
            "status": verdict.as_str(),
            "meaning": "Pass は bounded 観測系列を取得できたことだけを意味し、trigger 発生・regression 不存在・仮説証明を意味しない",
            "reasons": verdict_reasons,
        },
        "notes_limitations": limitations,
        "interpretation_guard": "NoTrigger is not hypothesis falsification; Unsupported is an observation limitation. Values from different APIs/layers are sequential observations, not an atomic snapshot.",
    });
    fs::write(
        &summary_path,
        serde_json::to_string_pretty(&summary).expect("summary serializes"),
    )
    .expect("summary artifact write");
    println!(
        "cpal_wasapi_probe_artifact: case={} events={} summary={}",
        spec.label,
        events_path.display(),
        summary_path.display()
    );
    (events_path, summary_path, verdict)
}

fn repo_name() -> String {
    env::var("RUVIFORM_RUN_REPO").unwrap_or_else(|_| "unknown".to_owned())
}

fn repo_sha() -> String {
    env::var("RUVIFORM_RUN_SHA")
        .or_else(|_| env::var("CI_COMMIT_SHA"))
        .or_else(|_| env::var("GITHUB_SHA"))
        .unwrap_or_else(|_| "unknown".to_owned())
}

const fn run_parameters() -> RunParameters {
    RunParameters {
        seed: 0x1118,
        fixture_version: 1,
        clock_config: VirtualClockConfig {
            sample_rate: SAMPLE_RATE,
            epoch: 0,
            offset_ticks: 0,
            drift_ppm: 0,
            jitter: JitterSpec::DISABLED,
        },
    }
}

fn endpoint_record() -> RunMetadata {
    RunMetadata::for_environment(
        CASE_ID,
        CaseRequirement::Required,
        VerificationLevel::ExtL3,
        EnvironmentKind::VirtualOsEndpoint,
        "cpal-wasapi-raw-clock-series-v1",
        run_parameters(),
        repo_name(),
        repo_sha(),
    )
    .with_platform(env::consts::OS, env::consts::ARCH)
    .with_expected(
        "bounded R01-R04/R08-cpal CPAL/WASAPI raw and adapter timestamp observation series",
    )
}

fn emit_record(meta: &RunMetadata) {
    let json = meta
        .to_json()
        .unwrap_or_else(|error| format!("{{\"serialize_error\":\"{error}\"}}"));
    eprintln!("run_metadata: {json}");
    let dir = env::var("CARGO_TARGET_TMPDIR")
        .ok()
        .or_else(|| option_env!("CARGO_TARGET_TMPDIR").map(str::to_owned));
    if let Some(dir) = dir {
        let file = format!(
            "run-metadata-{}.json",
            meta.case_id
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
        );
        let path = PathBuf::from(dir).join(file);
        match meta.save_json(&path) {
            Ok(()) => println!("run_metadata_path: {}", path.display()),
            Err(error) => eprintln!("run_metadata_path_error: {error}"),
        }
    }
}

fn write_run_metadata(result: CaseResult, observed: String, evidence: Vec<String>) {
    let mut meta = endpoint_record().with_result(result, observed);
    for item in evidence {
        meta = meta.with_evidence(item);
    }
    emit_record(&meta);
}

fn emit_not_run(reason: &str) {
    write_run_metadata(
        CaseResult::NotRun,
        reason.to_owned(),
        vec![
            "endpoint absence or platform incapability; absence is data, not success".to_owned(),
            match env::var(COMPARISON_DRIVER_ENV) {
                Ok(kind) if !kind.trim().is_empty() => {
                    format!("upstream_sysvad_comparison=observation_leg driver_kind={kind}")
                }
                _ => "upstream_sysvad_comparison=NotRun: not an upstream comparison leg".to_owned(),
            },
        ],
    );
    println!("virtual endpoint not present; treating absence as NotRun: {reason}");
}

struct ProbeOutcome {
    summaries: Vec<String>,
    not_run_cases: Vec<String>,
    unsupported_cases: Vec<String>,
    failed_cases: Vec<String>,
    total_cases: usize,
}

fn cpal_cases_from_env() -> Result<Vec<CpalCaseSpec>, String> {
    let all = cpal_case_matrix();
    let Ok(filter) = env::var(CASE_FILTER_ENV) else {
        return Ok(all);
    };
    let labels = filter
        .split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if labels.is_empty() {
        return Ok(all);
    }
    let mut selected = Vec::with_capacity(labels.len());
    let mut unknown = Vec::new();
    for label in labels {
        if let Some(case) = all.iter().copied().find(|case| case.label == label) {
            if !selected
                .iter()
                .any(|existing: &CpalCaseSpec| existing.label == case.label)
            {
                selected.push(case);
            }
        } else {
            unknown.push(label);
        }
    }
    if !unknown.is_empty() {
        return Err(format!(
            "unknown labels in {CASE_FILTER_ENV}: {} (known: {})",
            unknown.join(","),
            all.iter()
                .map(|case| case.label)
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    Ok(selected)
}

fn execute_probe(diagnostics: &DiagnosticsDir) -> Result<ProbeOutcome, String> {
    let selection = select_render_endpoint();
    let cases = cpal_cases_from_env()?;
    println!("rf1118 cpal case count: {}", cases.len());
    let mut outcome = ProbeOutcome {
        summaries: Vec::new(),
        not_run_cases: Vec::new(),
        unsupported_cases: Vec::new(),
        failed_cases: Vec::new(),
        total_cases: cases.len(),
    };
    for spec in cases {
        let run = match &selection {
            Ok(Some(endpoint)) => run_stream_case(spec, endpoint, &diagnostics.path),
            Ok(None) => not_run_case(spec, &diagnostics.path, "virtual render endpoint absent"),
            Err(error) => not_run_case(spec, &diagnostics.path, error),
        };
        let (_, summary_path, verdict) =
            write_case_artifacts(spec, &run, &diagnostics.path, diagnostics.set_by_test);
        outcome.summaries.push(summary_path.display().to_string());
        match verdict {
            CaseVerdict::Pass => {}
            CaseVerdict::NotRun => outcome.not_run_cases.push(spec.label.to_owned()),
            CaseVerdict::Unsupported => outcome.unsupported_cases.push(spec.label.to_owned()),
            CaseVerdict::Fail => outcome.failed_cases.push(spec.label.to_owned()),
        }
        println!(
            "cpal case {}: verdict={} cpal_events={} adapter_events={}",
            spec.label,
            verdict.as_str(),
            run.events.len(),
            run.adapter_events.len()
        );
    }
    Ok(outcome)
}

fn comparison_leg_record() -> Value {
    match env::var(COMPARISON_DRIVER_ENV) {
        Ok(kind) if !kind.trim().is_empty() => json!({
            "driver_kind": kind,
            "meaning": "この artifact は RVF/upstream comparison の片側 leg の bounded observation である。comparison verdict 自体は workflow/controller の集約 artifact が所有する。",
        }),
        _ => json!({
            "driver_kind": "unspecified",
            "meaning": "comparison leg として実行されていない通常の CPAL probe 観測",
        }),
    }
}

#[test]
#[ignore = "manual EXT-L3 virtual endpoint lane; requires a provisioned virtual render endpoint"]
fn cpal_wasapi_scheduling_probe() {
    let diagnostics = match ensure_diagnostics_dir() {
        Ok(diagnostics) => diagnostics,
        Err(error) => {
            write_run_metadata(
                CaseResult::Fail,
                format!("diagnostics environment setup failed: {error}"),
                vec!["cpal diagnostics setup before stream open".to_owned()],
            );
            panic!("cpal WASAPI scheduling probe setup failed: {error}");
        }
    };
    let outcome = match execute_probe(&diagnostics) {
        Ok(outcome) => outcome,
        Err(error) => {
            write_run_metadata(
                CaseResult::Fail,
                format!("cpal probe input invalid: {error}"),
                vec!["case selector or endpoint selector validation".to_owned()],
            );
            panic!("cpal WASAPI scheduling probe input invalid: {error}");
        }
    };
    let comparison_evidence = match env::var(COMPARISON_DRIVER_ENV) {
        Ok(kind) if !kind.trim().is_empty() => {
            format!("upstream_sysvad_comparison=observation_leg driver_kind={kind}")
        }
        _ => "upstream_sysvad_comparison=NotRun: not an upstream comparison leg".to_owned(),
    };
    let evidence = vec![
        format!("summary_artifacts={}", outcome.summaries.join(";")),
        comparison_evidence,
    ];
    if outcome.not_run_cases.len() == outcome.total_cases {
        emit_not_run("virtual render endpoint absent or host enumeration failed");
        return;
    }
    if !outcome.failed_cases.is_empty() {
        let observed = format!(
            "cpal case execution failures: {}",
            outcome.failed_cases.join(",")
        );
        write_run_metadata(CaseResult::Fail, observed.clone(), evidence);
        panic!("cpal WASAPI scheduling probe failed: {observed}");
    }
    if !outcome.unsupported_cases.is_empty() {
        let observed = format!(
            "cpal case observation unsupported: {}",
            outcome.unsupported_cases.join(",")
        );
        write_run_metadata(CaseResult::Unsupported, observed.clone(), evidence);
        panic!("cpal WASAPI scheduling probe unsupported: {observed}");
    }
    write_run_metadata(
        CaseResult::Pass,
        format!("{} bounded cpal cases completed", outcome.total_cases),
        evidence,
    );
}

fn synthetic_adapter(callback_index: u64, host_ns: u64, callback_ns: i64) -> AdapterTimestampEvent {
    AdapterTimestampEvent {
        callback_index,
        frames: u64::try_from(REQUESTED_FRAMES).unwrap_or(u64::MAX),
        callback_ns,
        playback_ns: Some(callback_ns + 500),
        host_monotonic_ns: host_ns,
        supply_frame_cursor: callback_index * u64::try_from(REQUESTED_FRAMES).unwrap_or(u64::MAX),
    }
}

#[test]
fn supply_frame_correlation_matches_split_adapter_partition() {
    let sample = CpalSample {
        seq: 1,
        process_ordinal: 7,
        wake_index: 7,
        frames_written_before: Some(0),
        frames_written_after: Some(960),
        ..CpalSample::default()
    };
    let adapter_events = vec![
        synthetic_adapter(0, 1_000, 10_000),
        AdapterTimestampEvent {
            callback_index: 1,
            host_monotonic_ns: 1_050,
            callback_ns: 20_000,
            playback_ns: Some(20_500),
            supply_frame_cursor: 480,
            ..synthetic_adapter(1, 1_050, 20_000)
        },
    ];
    let correlation = correlate_adapter_supply_frames(&[sample], &adapter_events);
    assert_eq!(correlation.cpal_write_windows, 1);
    assert_eq!(correlation.complete_adapter_matches, 1);
    assert_eq!(correlation.frame_count_mismatches, 0);
    assert_eq!(correlation.adapter_cursor_mismatches, 0);
    assert_eq!(correlation.unconsumed_adapter_callbacks, 0);
}

#[test]
fn cpal_case_matrix_is_fixed_and_bounded() {
    let cases = cpal_case_matrix();
    assert_eq!(cases.len(), 14);
    assert_eq!(cases.iter().filter(|case| case.family == "R02").count(), 4);
    assert_eq!(cases.iter().filter(|case| case.family == "R03").count(), 4);
    assert_eq!(cases.iter().filter(|case| case.family == "R04").count(), 4);
    assert!(cases.iter().any(|case| case.family == "R01"));
    assert!(cases.iter().any(|case| case.family == "R08-cpal"));
    assert!(
        cases
            .iter()
            .filter(|case| case.family == "R04")
            .all(|case| {
                case.initial_delay_us == 25_000 && (32..=35).contains(&case.injection_wake_index)
            })
    );
}

#[test]
fn cpal_case_matrix_contains_bounded_upstream_comparison_subset() {
    let cases = cpal_case_matrix();
    let wanted = ["r01-control", "r03-post8_47ms", "r08-cpal-raw"];
    let selected = cases
        .iter()
        .filter(|case| wanted.contains(&case.label))
        .map(|case| case.label)
        .collect::<Vec<_>>();
    assert_eq!(selected, wanted);
}

#[test]
fn endpoint_selection_policy_exact_name_is_case_insensitive() {
    let policy = EndpointSelectionPolicy::ExactName("SYSVAD Wave Speaker".to_owned());
    assert!(policy.matches("sysvad wave speaker"));
    assert!(!policy.matches("SYSVAD Wave Speaker Headphone"));
    assert!(!policy.matches("Ruviform Cable Input"));
}

#[test]
fn adapter_analysis_classifies_close_callbacks_as_surrogate_burst() {
    let events = vec![
        synthetic_adapter(1, 1_000_000, 1_000_000),
        synthetic_adapter(2, 1_000_050, 1_000_000),
        synthetic_adapter(3, 11_000_000, 2_000_000),
    ];
    let analysis = analyze_adapter_events(&events);
    assert_eq!(analysis.burst_chunk_count, 1);
    assert_eq!(analysis.model_residuals.len(), 1);
}

#[test]
fn adapter_analysis_counts_callback_and_playback_regressions() {
    let mut events = vec![
        synthetic_adapter(1, 1_000_000, 10_000),
        synthetic_adapter(2, 11_000_000, 9_000),
    ];
    events[1].playback_ns = Some(9_500);
    let analysis = analyze_adapter_events(&events);
    assert_eq!(analysis.callback_timestamp.regressions, 1);
    assert_eq!(analysis.playback_timestamp.regressions, 1);
}
