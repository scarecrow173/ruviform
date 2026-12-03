//! rf#1118 diagnostic Native WASAPI render-only raw clock probe.
//!
//! This integration test intentionally bypasses CPAL. It is not a production
//! timestamp implementation and does not weaken the consumer oracle.

#[cfg(windows)]
use std::fs;
use std::path::PathBuf;

use ruviform_audio_test::clock::{JitterSpec, VirtualClockConfig};
use ruviform_audio_test::metadata::{
    CaseRequirement, CaseResult, EnvironmentKind, RunMetadata, RunParameters, VerificationLevel,
};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use serde_json::json;

const CASE_ID: &str = "rf1118.audio.virtual-endpoint.native-wasapi-scheduling-probe";
#[cfg(windows)]
const EVENT_CAPACITY: usize = 768;
#[cfg(windows)]
const OBSERVATION_MS: u64 = 1_200;
#[cfg(windows)]
const INJECTION_WAKE_INDEX: u64 = 32;
const BURST_INTERVAL_NS: i64 = 100_000;
const SAMPLE_RATE: u32 = 48_000;
#[cfg(windows)]
const CHANNELS: u16 = 2;
#[cfg(windows)]
const BITS_PER_SAMPLE: u16 = 32;
#[cfg(windows)]
const BLOCK_ALIGN: u16 = CHANNELS * (BITS_PER_SAMPLE / 8);
const PERIOD_FRAMES: u32 = 480;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ApiStatus {
    Ok,
    SFalse,
    Error,
    Unavailable,
    NotAttempted,
}

#[cfg(windows)]
impl ApiStatus {
    fn from_hresult(value: i32) -> Self {
        match value {
            0 => Self::Ok,
            1 => Self::SFalse,
            _ => Self::Error,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum NativeEventKind {
    Lifecycle,
    Wait,
    Delay,
    WriteChunk,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum WaitResult {
    Signaled,
    Timeout,
    Error,
    NotAttempted,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TriggerStatus {
    Burst,
    NoTrigger,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct NativeProbeEvent {
    seq: u64,
    kind: NativeEventKind,
    host_qpc_before: u64,
    host_qpc_after: u64,
    host_qpc_frequency: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    wait_result: Option<WaitResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wake_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    write_in_wakeup: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chunk_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requested_delay_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_delay_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifecycle: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifecycle_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifecycle_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    padding_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    padding_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    padding_host_qpc_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    padding_host_qpc_after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    padding_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    buffer_size_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    available_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_host_qpc_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_host_qpc_after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_frames: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_qpc_100ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_position_frequency: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_frequency_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_frequency_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_position_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_position_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_position_host_qpc_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_position_host_qpc_after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_position_frames: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_position_qpc_100ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    get_buffer_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    get_buffer_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    get_buffer_host_qpc_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    get_buffer_host_qpc_after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_buffer_status: Option<ApiStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_buffer_hresult: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_buffer_host_qpc_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_buffer_host_qpc_after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requested_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    released_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_flags: Option<u32>,
    cumulative_supplied_frames: u64,
    epoch: u32,
}

impl NativeProbeEvent {
    fn new(
        kind: NativeEventKind,
        host_qpc_before: u64,
        host_qpc_after: u64,
        frequency: u64,
    ) -> Self {
        Self {
            seq: 0,
            kind,
            host_qpc_before,
            host_qpc_after,
            host_qpc_frequency: frequency,
            wait_result: None,
            wake_index: None,
            write_in_wakeup: None,
            chunk_index: None,
            requested_delay_us: None,
            actual_delay_us: None,
            lifecycle: None,
            lifecycle_status: None,
            lifecycle_hresult: None,
            padding_status: None,
            padding_hresult: None,
            padding_host_qpc_before: None,
            padding_host_qpc_after: None,
            padding_frames: None,
            buffer_size_frames: None,
            available_frames: None,
            stream_position_status: None,
            stream_position_hresult: None,
            stream_position_host_qpc_before: None,
            stream_position_host_qpc_after: None,
            stream_position_frames: None,
            stream_position_qpc_100ns: None,
            stream_position_frequency: None,
            stream_frequency_status: None,
            stream_frequency_hresult: None,
            device_position_status: None,
            device_position_hresult: None,
            device_position_host_qpc_before: None,
            device_position_host_qpc_after: None,
            device_position_frames: None,
            device_position_qpc_100ns: None,
            get_buffer_status: None,
            get_buffer_hresult: None,
            get_buffer_host_qpc_before: None,
            get_buffer_host_qpc_after: None,
            release_buffer_status: None,
            release_buffer_hresult: None,
            release_buffer_host_qpc_before: None,
            release_buffer_host_qpc_after: None,
            requested_frames: None,
            released_frames: None,
            release_flags: None,
            cumulative_supplied_frames: 0,
            epoch: 0,
        }
    }
}

#[cfg(windows)]
struct EventLog {
    events: Vec<NativeProbeEvent>,
    overflow_count: u64,
    next_seq: u64,
}

#[cfg(windows)]
impl EventLog {
    fn new(capacity: usize) -> Self {
        Self {
            events: Vec::with_capacity(capacity),
            overflow_count: 0,
            next_seq: 0,
        }
    }

    fn push(&mut self, mut event: NativeProbeEvent) {
        event.seq = self.next_seq;
        self.next_seq += 1;
        if self.events.len() < self.events.capacity() {
            self.events.push(event);
        } else {
            self.overflow_count += 1;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct NativeCaseSpec {
    label: &'static str,
    family: &'static str,
    iteration: u8,
    initial_delay_us: u64,
    post_burst_delay_us: Option<u64>,
    phase_offset_us: u64,
}

fn native_case_matrix() -> Vec<NativeCaseSpec> {
    let mut cases = Vec::new();
    cases.push(NativeCaseSpec {
        label: "r01-control",
        family: "R01",
        iteration: 1,
        initial_delay_us: 0,
        post_burst_delay_us: None,
        phase_offset_us: 0,
    });
    for delay in [15_000_u64, 25_000_u64] {
        for iteration in 1..=2 {
            cases.push(NativeCaseSpec {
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
                phase_offset_us: 0,
            });
        }
    }
    for (label, delay) in [
        ("r03-post7ms", 7_000_u64),
        ("r03-post8_47ms", 8_470_u64),
        ("r03-post10ms", 10_000_u64),
        ("r03-post12ms", 12_000_u64),
    ] {
        cases.push(NativeCaseSpec {
            label,
            family: "R03",
            iteration: 1,
            initial_delay_us: 25_000,
            post_burst_delay_us: Some(delay),
            phase_offset_us: 0,
        });
    }
    for (label, phase) in [
        ("r04-phase0ms", 0_u64),
        ("r04-phase2ms", 2_000_u64),
        ("r04-phase5ms", 5_000_u64),
        ("r04-phase8ms", 8_000_u64),
    ] {
        cases.push(NativeCaseSpecFix::spec(label, phase));
    }
    cases.push(NativeCaseSpec {
        label: "r08-native",
        family: "R08-native",
        iteration: 1,
        initial_delay_us: 0,
        post_burst_delay_us: None,
        phase_offset_us: 0,
    });
    cases
}

struct NativeCaseSpecFix;

impl NativeCaseSpecFix {
    fn spec(label: &'static str, phase_offset_us: u64) -> NativeCaseSpec {
        NativeCaseSpec {
            label,
            family: "R04",
            iteration: 1,
            initial_delay_us: 20_000 + phase_offset_us,
            post_burst_delay_us: None,
            phase_offset_us,
        }
    }
}

fn signed_delta(current: u64, previous: u64) -> i64 {
    current.wrapping_sub(previous).cast_signed()
}

fn ticks_to_ns(delta: i64, frequency: u64) -> i64 {
    if frequency == 0 {
        return 0;
    }
    i64::try_from((i128::from(delta) * 1_000_000_000_i128) / i128::from(frequency))
        .unwrap_or(if delta < 0 { i64::MIN } else { i64::MAX })
}

#[derive(Clone, Debug, Serialize)]
struct ModelResidual {
    burst_chunk_index: u32,
    next_chunk_index: u32,
    b_ns: i64,
    d_ns: i64,
    p_ns: i64,
    predicted_ns: i64,
    actual_ns: i64,
    residual_ns: i64,
}

#[derive(Clone, Debug, Serialize)]
struct NativeAnalysis {
    write_events: usize,
    wait_timeouts: u64,
    burst_chunk_count: u64,
    raw_qpc_regressions: u64,
    stream_position_regressions: u64,
    device_position_regressions: u64,
    non_burst_raw_qpc_regressions: u64,
    trigger_conditional_raw_qpc_regressions: u64,
    first_regression_chunk: Option<u32>,
    trigger_status: TriggerStatus,
    model_residuals: Vec<ModelResidual>,
}

#[derive(Clone, Copy, Default)]
struct WriteSample {
    chunk_index: u32,
    wake_index: u64,
    write_in_wakeup: u32,
    qpc_ns: i64,
    stream_position: u64,
    device_position: Option<u64>,
    getbuffer_qpc: u64,
    frequency: u64,
    valid: bool,
}

fn extract_sample(event: &NativeProbeEvent) -> WriteSample {
    if event.kind != NativeEventKind::WriteChunk
        || event.get_buffer_status != Some(ApiStatus::Ok)
        || event.release_buffer_status != Some(ApiStatus::Ok)
    {
        return WriteSample::default();
    }
    let Some(chunk_index) = event.chunk_index else {
        return WriteSample::default();
    };
    let Some(qpc) = event.stream_position_qpc_100ns else {
        return WriteSample::default();
    };
    WriteSample {
        chunk_index,
        wake_index: event.wake_index.unwrap_or_default(),
        write_in_wakeup: event.write_in_wakeup.unwrap_or_default(),
        qpc_ns: (qpc * 100).cast_signed(),
        stream_position: event.stream_position_frames.unwrap_or_default(),
        device_position: event.device_position_frames,
        getbuffer_qpc: event.get_buffer_host_qpc_before.unwrap_or_default(),
        frequency: event.host_qpc_frequency,
        valid: true,
    }
}

#[expect(clippy::too_many_lines)]
fn analyze_events(events: &[NativeProbeEvent], event_overflow: u64) -> NativeAnalysis {
    let mut write_samples = events
        .iter()
        .filter_map(|event| {
            let sample = extract_sample(event);
            sample.valid.then_some(sample)
        })
        .collect::<Vec<_>>();
    write_samples.sort_by_key(|sample| sample.chunk_index);

    let wait_timeouts = events
        .iter()
        .filter(|event| event.wait_result == Some(WaitResult::Timeout))
        .count() as u64;
    let mut burst_chunk_count = 0_u64;
    let mut raw_qpc_regressions = 0_u64;
    let mut stream_position_regressions = 0_u64;
    let mut device_position_regressions = 0_u64;
    let mut non_burst_raw_qpc_regressions = 0_u64;
    let mut trigger_conditional_raw_qpc_regressions = 0_u64;
    let mut first_regression_chunk = None;
    let mut model_residuals = Vec::new();
    let mut previous: Option<WriteSample> = None;
    let mut last_burst: Option<(WriteSample, i64, i64)> = None;
    let mut recent_burst = false;

    for sample in &write_samples {
        let mut is_burst = false;
        if let Some(prev) = previous {
            let host_delta_ns = ticks_to_ns(
                signed_delta(sample.getbuffer_qpc, prev.getbuffer_qpc),
                sample.frequency,
            );
            let qpc_delta_ns = sample.qpc_ns - prev.qpc_ns;
            if sample.wake_index == prev.wake_index
                && sample.write_in_wakeup > 1
                && (0..BURST_INTERVAL_NS).contains(&host_delta_ns)
            {
                is_burst = true;
                burst_chunk_count += 1;
                last_burst = Some((*sample, host_delta_ns, qpc_delta_ns));
            }

            let qpc_regression = qpc_delta_ns < 0;
            if qpc_regression {
                raw_qpc_regressions += 1;
                if first_regression_chunk.is_none() {
                    first_regression_chunk = Some(sample.chunk_index);
                }
                if !recent_burst && !is_burst {
                    non_burst_raw_qpc_regressions += 1;
                }
            }
            if signed_delta(sample.stream_position, prev.stream_position) < 0 {
                stream_position_regressions += 1;
            }
            if let (Some(current), Some(before)) = (sample.device_position, prev.device_position)
                && signed_delta(current, before) < 0
            {
                device_position_regressions += 1;
            }

            if !is_burst && recent_burst {
                if qpc_regression {
                    trigger_conditional_raw_qpc_regressions += 1;
                }
                if let Some((burst_sample, b_ns, p_ns)) = last_burst
                    && model_residuals.len() < 8
                {
                    let d_ns = host_delta_ns;
                    let predicted_ns = b_ns + d_ns - p_ns;
                    let actual_ns = qpc_delta_ns;
                    model_residuals.push(ModelResidual {
                        burst_chunk_index: burst_sample.chunk_index,
                        next_chunk_index: sample.chunk_index,
                        b_ns,
                        d_ns,
                        p_ns,
                        predicted_ns,
                        actual_ns,
                        residual_ns: actual_ns - predicted_ns,
                    });
                }
            }
        }
        recent_burst = is_burst;
        previous = Some(*sample);
    }

    let trigger_status =
        if write_samples.is_empty() || (event_overflow > 0 && write_samples.len() < 2) {
            TriggerStatus::Unsupported
        } else if burst_chunk_count > 0 {
            TriggerStatus::Burst
        } else {
            TriggerStatus::NoTrigger
        };

    NativeAnalysis {
        write_events: write_samples.len(),
        wait_timeouts,
        burst_chunk_count,
        raw_qpc_regressions,
        stream_position_regressions,
        device_position_regressions,
        non_burst_raw_qpc_regressions,
        trigger_conditional_raw_qpc_regressions,
        first_regression_chunk,
        trigger_status,
        model_residuals,
    }
}

fn repo_name() -> String {
    std::env::var("RUVIFORM_RUN_REPO").unwrap_or_else(|_| "unknown".to_owned())
}

fn repo_sha() -> String {
    std::env::var("RUVIFORM_RUN_SHA")
        .or_else(|_| std::env::var("CI_COMMIT_SHA"))
        .or_else(|_| std::env::var("GITHUB_SHA"))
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
    let expected = if std::env::var_os("RF1118_NATIVE_ENDPOINT_ID").is_some() {
        "bounded R01/R03-post8.47ms/R08-native observation on the exact render endpoint"
    } else {
        "bounded R01-R04/R08-native native WASAPI raw clock observation series"
    };
    RunMetadata::for_environment(
        CASE_ID,
        CaseRequirement::Required,
        VerificationLevel::ExtL3,
        EnvironmentKind::VirtualOsEndpoint,
        "native-wasapi-raw-clock-series-v1",
        run_parameters(),
        repo_name(),
        repo_sha(),
    )
    .with_platform(std::env::consts::OS, std::env::consts::ARCH)
    .with_expected(expected)
}

fn emit_record(meta: &RunMetadata) {
    let json = meta
        .to_json()
        .unwrap_or_else(|error| format!("{{\"serialize_error\":\"{error}\"}}"));
    eprintln!("run_metadata: {json}");
    let dir = std::env::var("CARGO_TARGET_TMPDIR")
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
            "comparison verdict is owned by the workflow aggregate".to_owned(),
        ],
    );
    println!("virtual endpoint not present; treating absence as NotRun: {reason}");
}

#[cfg(windows)]
fn artifact_paths(case_label: &str) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    (
        root.join(format!("native-wasapi-events-{case_label}.jsonl")),
        root.join(format!("native-wasapi-summary-{case_label}.json")),
    )
}

#[cfg(windows)]
mod imp {
    #![expect(unsafe_code)]

    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::ptr;
    use std::thread;
    use std::time::{Duration, Instant};
    use windows::Win32::Devices::Properties;
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Media::Audio::{
        self, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioClient,
        IAudioClock, IAudioClock2, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eRender,
    };
    use windows::Win32::Media::KernelStreaming::{
        KSAUDIO_SPEAKER_DIRECTOUT, WAVE_FORMAT_EXTENSIBLE,
    };
    use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PropVariantToStringAlloc,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, STGM_READ,
    };
    use windows::Win32::System::Performance;
    use windows::core::{Interface, PWSTR};

    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    fn qpc() -> (u64, u64) {
        let mut frequency = 0_i64;
        let mut counter = 0_i64;
        unsafe {
            Performance::QueryPerformanceFrequency(&raw mut frequency).expect("qpc frequency");
            Performance::QueryPerformanceCounter(&raw mut counter).expect("qpc counter");
        }
        (counter.cast_unsigned(), frequency.cast_unsigned())
    }

    fn event_now(kind: NativeEventKind) -> NativeProbeEvent {
        let (now, frequency) = qpc();
        NativeProbeEvent::new(kind, now, now, frequency)
    }

    fn hresult_status(value: windows::core::HRESULT) -> (ApiStatus, i32) {
        (ApiStatus::from_hresult(value.0), value.0)
    }

    struct ComGuard {
        initialized: bool,
    }

    impl ComGuard {
        fn initialize() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() {
                Ok(Self { initialized: true })
            } else if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE {
                Ok(Self { initialized: false })
            } else {
                Err(format!(
                    "CoInitializeEx failed: 0x{:08x}",
                    hr.0.cast_unsigned()
                ))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.initialized {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct EventHandle(windows::Win32::Foundation::HANDLE);

    impl EventHandle {
        fn create() -> Result<Self, String> {
            let handle = unsafe { CreateEventW(None, false, false, None) }
                .map_err(|error| format!("CreateEventW failed: {error}"))?;
            Ok(Self(handle))
        }
    }

    impl Drop for EventHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn pwstr_to_string(value: PWSTR) -> String {
        if value.is_null() {
            return String::new();
        }
        let mut len = 0_usize;
        unsafe {
            while *value.0.add(len) != 0 {
                len += 1;
                if len > 4096 {
                    break;
                }
            }
            let slice = std::slice::from_raw_parts(value.0, len);
            OsString::from_wide(slice).to_string_lossy().into_owned()
        }
    }

    fn friendly_name(device: &IMMDevice) -> Option<String> {
        unsafe {
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let key_value = Properties::DEVPKEY_Device_FriendlyName;
            let key = (&raw const key_value).cast();
            let mut value = store.GetValue(key).ok()?;
            let name_pwstr = PropVariantToStringAlloc(&raw const value).ok()?;
            let name = pwstr_to_string(name_pwstr);
            CoTaskMemFree(Some(name_pwstr.as_ptr().cast()));
            let _ = PropVariantClear(&raw mut value);
            (!name.is_empty()).then_some(name)
        }
    }

    fn select_endpoint() -> Result<Option<(IMMDevice, String, String)>, String> {
        let expected_id = std::env::var("RF1118_NATIVE_ENDPOINT_ID").ok();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|error| format!("MMDeviceEnumerator create failed: {error}"))?;
            let collection = enumerator
                .EnumAudioEndpoints(eRender, Audio::DEVICE_STATE_ACTIVE)
                .map_err(|error| format!("EnumAudioEndpoints failed: {error}"))?;
            let count = collection
                .GetCount()
                .map_err(|error| format!("endpoint count failed: {error}"))?;
            for index in 0..count {
                let device = collection
                    .Item(index)
                    .map_err(|error| format!("endpoint item failed: {error}"))?;
                let name = friendly_name(&device).unwrap_or_default();
                let id_pwstr = device
                    .GetId()
                    .map_err(|error| format!("endpoint id failed: {error}"))?;
                let id = pwstr_to_string(id_pwstr);
                CoTaskMemFree(Some(id_pwstr.as_ptr().cast()));
                if let Some(expected_id) = &expected_id {
                    if id.eq_ignore_ascii_case(expected_id) {
                        return Ok(Some((device, name, id)));
                    }
                    continue;
                }
                let lowered = name.to_ascii_lowercase();
                if [
                    "vb-cable",
                    "vb audio",
                    "vb-audio",
                    "cable input",
                    "cable output",
                    "hi-fi cable",
                    "hifi-cable",
                    "virtual audio cable",
                    "voicemeeter",
                ]
                .iter()
                .any(|hint| lowered.contains(hint))
                {
                    return Ok(Some((device, name, id)));
                }
            }
            Ok(None)
        }
    }

    fn wave_format() -> WAVEFORMATEXTENSIBLE {
        let format = WAVEFORMATEX {
            wFormatTag: u16::try_from(WAVE_FORMAT_EXTENSIBLE).expect("extensible tag fits u16"),
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(BLOCK_ALIGN),
            nBlockAlign: BLOCK_ALIGN,
            wBitsPerSample: BITS_PER_SAMPLE,
            cbSize: 22,
        };
        WAVEFORMATEXTENSIBLE {
            Format: format,
            Samples: Audio::WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: BITS_PER_SAMPLE,
            },
            dwChannelMask: KSAUDIO_SPEAKER_DIRECTOUT,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        }
    }

    #[derive(Clone)]
    pub(super) struct StreamFacts {
        pub endpoint_name: String,
        pub endpoint_id: String,
        pub device_period_100ns: u64,
        pub minimum_period_100ns: u64,
        pub buffer_size_frames: u32,
        pub clock2_availability: &'static str,
        pub execution_error: Option<String>,
    }

    pub(super) struct CaseRun {
        pub events: Vec<NativeProbeEvent>,
        pub overflow_count: u64,
        pub facts: Option<StreamFacts>,
    }

    fn lifecycle_event(
        log: &mut EventLog,
        lifecycle: &'static str,
        status: ApiStatus,
        hresult: Option<i32>,
    ) {
        let mut event = event_now(NativeEventKind::Lifecycle);
        event.lifecycle = Some(lifecycle);
        event.lifecycle_status = Some(status);
        event.lifecycle_hresult = hresult;
        log.push(event);
    }

    pub(super) fn run_case(spec: NativeCaseSpec) -> Result<CaseRun, String> {
        thread::spawn(move || run_case_on_worker(spec))
            .join()
            .map_err(|_| "native probe worker panicked".to_owned())
    }

    fn run_case_on_worker(spec: NativeCaseSpec) -> CaseRun {
        let mut log = EventLog::new(EVENT_CAPACITY);
        let result = run_case_inner(spec, &mut log);
        let mut facts = result.as_ref().ok().cloned();
        if let Some(fact) = facts.as_mut() {
            fact.execution_error = None;
        }
        let execution_error = result.err();
        if let Some(error) = execution_error {
            let mut fallback = StreamFacts {
                endpoint_name: String::new(),
                endpoint_id: String::new(),
                device_period_100ns: 0,
                minimum_period_100ns: 0,
                buffer_size_frames: 0,
                clock2_availability: "not-attempted",
                execution_error: Some(error.clone()),
            };
            if let Some(mut existing) = facts.take() {
                existing.execution_error = Some(error);
                fallback = existing;
            } else {
                lifecycle_event(&mut log, "case-unsupported", ApiStatus::Error, None);
            }
            facts = Some(fallback);
        }
        CaseRun {
            events: log.events,
            overflow_count: log.overflow_count,
            facts,
        }
    }

    #[expect(clippy::too_many_lines)]
    fn run_case_inner(spec: NativeCaseSpec, log: &mut EventLog) -> Result<StreamFacts, String> {
        let _com = ComGuard::initialize()?;
        lifecycle_event(log, "com-initialized", ApiStatus::Ok, None);
        let Some((device, endpoint_name, endpoint_id)) = select_endpoint()? else {
            lifecycle_event(log, "endpoint-absent", ApiStatus::Unavailable, None);
            return Err("virtual render endpoint absent".to_owned());
        };
        lifecycle_event(log, "endpoint-selected", ApiStatus::Ok, None);

        unsafe {
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|error| format!("IAudioClient activation failed: {error}"))?;
            let format = wave_format();
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    100_000,
                    0,
                    &raw const format.Format,
                    None,
                )
                .map_err(|error| format!("IAudioClient::Initialize failed: {error}"))?;
            lifecycle_event(log, "audio-client-initialized", ApiStatus::Ok, None);

            let event_handle = EventHandle::create()?;
            client
                .SetEventHandle(event_handle.0)
                .map_err(|error| format!("SetEventHandle failed: {error}"))?;
            let mut default_period = 0_i64;
            let mut minimum_period = 0_i64;
            client
                .GetDevicePeriod(Some(&raw mut default_period), Some(&raw mut minimum_period))
                .map_err(|error| format!("GetDevicePeriod failed: {error}"))?;
            let buffer_size = client
                .GetBufferSize()
                .map_err(|error| format!("GetBufferSize failed: {error}"))?;
            let clock: IAudioClock = client
                .GetService()
                .map_err(|error| format!("IAudioClock GetService failed: {error}"))?;
            let render: IAudioRenderClient = client
                .GetService()
                .map_err(|error| format!("IAudioRenderClient GetService failed: {error}"))?;
            let clock2 = clock.cast::<IAudioClock2>().ok();
            let clock2_availability = if clock2.is_some() {
                "available"
            } else {
                "unavailable"
            };

            let period_frames = if default_period > 0 {
                u32::try_from(
                    (default_period.cast_unsigned() * u64::from(SAMPLE_RATE)).div_ceil(10_000_000),
                )
                .unwrap_or(PERIOD_FRAMES)
                .max(1)
            } else {
                PERIOD_FRAMES
            };

            client
                .Start()
                .map_err(|error| format!("IAudioClient::Start failed: {error}"))?;
            lifecycle_event(log, "stream-started", ApiStatus::Ok, None);
            let started = Instant::now();
            let mut wake_index = 0_u64;
            let mut chunk_index = 0_u32;
            let mut supplied_frames = 0_u64;
            let mut injected = false;
            let mut post_delay_pending = false;

            while started.elapsed() < Duration::from_millis(OBSERVATION_MS) {
                let (before, frequency) = qpc();
                let wait = WaitForSingleObject(event_handle.0, 100);
                let (after, _) = qpc();
                let mut wait_event =
                    NativeProbeEvent::new(NativeEventKind::Wait, before, after, frequency);
                wait_event.wait_result = Some(if wait == WAIT_OBJECT_0 {
                    WaitResult::Signaled
                } else if wait.0 == WAIT_TIMEOUT.0 {
                    WaitResult::Timeout
                } else {
                    WaitResult::Error
                });
                wait_event.wake_index = Some(wake_index);
                wait_event.cumulative_supplied_frames = supplied_frames;
                log.push(wait_event);
                if wait != WAIT_OBJECT_0 {
                    continue;
                }
                wake_index += 1;

                if !injected && spec.initial_delay_us > 0 && wake_index == INJECTION_WAKE_INDEX {
                    injected = true;
                    let before_delay = Instant::now();
                    thread::sleep(Duration::from_micros(spec.initial_delay_us));
                    let (done, frequency) = qpc();
                    let mut delay_event =
                        NativeProbeEvent::new(NativeEventKind::Delay, before, done, frequency);
                    delay_event.requested_delay_us = Some(spec.initial_delay_us);
                    delay_event.actual_delay_us =
                        Some(u64::try_from(before_delay.elapsed().as_micros()).unwrap_or(u64::MAX));
                    delay_event.wake_index = Some(wake_index);
                    delay_event.cumulative_supplied_frames = supplied_frames;
                    log.push(delay_event);
                    if spec.post_burst_delay_us.is_some() {
                        post_delay_pending = true;
                    }
                }

                let mut write_in_wakeup = 0_u32;
                for _drain in 0..8 {
                    let mut padding = 0_u32;
                    let (padding_before, _) = qpc();
                    let padding_hr =
                        (client.vtable().GetCurrentPadding)(client.as_raw(), &raw mut padding);
                    let (padding_after, _) = qpc();
                    let (padding_status, padding_code) = hresult_status(padding_hr);
                    if padding_status != ApiStatus::Ok {
                        lifecycle_event(
                            log,
                            "padding-query-failed",
                            padding_status,
                            Some(padding_code),
                        );
                        return Err(format!("GetCurrentPadding failed: 0x{padding_code:08x}"));
                    }
                    let available = buffer_size.saturating_sub(padding);
                    if available == 0 {
                        break;
                    }
                    let mut frames_to_write = available.min(period_frames);
                    if available < period_frames {
                        frames_to_write = available;
                    }

                    let (clock_before, _) = qpc();
                    let mut stream_position = 0_u64;
                    let mut stream_qpc = 0_u64;
                    let clock_hr = (clock.vtable().GetPosition)(
                        clock.as_raw(),
                        &raw mut stream_position,
                        &raw mut stream_qpc,
                    );
                    let (clock_after, _) = qpc();
                    let (stream_status, stream_hresult) = hresult_status(clock_hr);
                    let mut stream_frequency = 0_u64;
                    let frequency_hr =
                        (clock.vtable().GetFrequency)(clock.as_raw(), &raw mut stream_frequency);
                    let (frequency_status, frequency_code) = hresult_status(frequency_hr);

                    let (device_before, _) = qpc();
                    let mut device_position = 0_u64;
                    let mut device_qpc = 0_u64;
                    let (device_status, device_hresult) = if let Some(clock2_ref) = clock2.as_ref()
                    {
                        let hr = (clock2_ref.vtable().GetDevicePosition)(
                            clock2_ref.as_raw(),
                            &raw mut device_position,
                            &raw mut device_qpc,
                        );
                        hresult_status(hr)
                    } else {
                        (ApiStatus::Unavailable, 0)
                    };
                    let (device_after, _) = qpc();

                    chunk_index += 1;
                    write_in_wakeup += 1;
                    let (get_before, _) = qpc();
                    let mut data = ptr::null_mut::<u8>();
                    let get_hr = (render.vtable().GetBuffer)(
                        render.as_raw(),
                        frames_to_write,
                        &raw mut data,
                    );
                    let (get_after, frequency) = qpc();
                    let (get_status, get_code) = hresult_status(get_hr);
                    let mut release_status = ApiStatus::NotAttempted;
                    let mut release_code = None;
                    let mut release_before = None;
                    let mut release_after = None;
                    let mut released_frames = None;
                    if get_status == ApiStatus::Ok && !data.is_null() {
                        ptr::write_bytes(
                            data,
                            0,
                            frames_to_write as usize * usize::from(BLOCK_ALIGN),
                        );
                        let (rb, _) = qpc();
                        let release_hr =
                            (render.vtable().ReleaseBuffer)(render.as_raw(), frames_to_write, 0);
                        let (ra, _) = qpc();
                        let (status, code) = hresult_status(release_hr);
                        release_status = status;
                        release_code = Some(code);
                        release_before = Some(rb);
                        release_after = Some(ra);
                        if status == ApiStatus::Ok {
                            supplied_frames += u64::from(frames_to_write);
                            released_frames = Some(frames_to_write);
                        }
                    }

                    let mut event = NativeProbeEvent::new(
                        NativeEventKind::WriteChunk,
                        get_before,
                        get_after,
                        frequency,
                    );
                    event.wake_index = Some(wake_index);
                    event.write_in_wakeup = Some(write_in_wakeup);
                    event.chunk_index = Some(chunk_index);
                    event.padding_status = Some(padding_status);
                    event.padding_hresult = Some(padding_code);
                    event.padding_host_qpc_before = Some(padding_before);
                    event.padding_host_qpc_after = Some(padding_after);
                    event.padding_frames = Some(padding);
                    event.buffer_size_frames = Some(buffer_size);
                    event.available_frames = Some(available);
                    event.stream_position_status = Some(stream_status);
                    event.stream_position_hresult = Some(stream_hresult);
                    event.stream_position_host_qpc_before = Some(clock_before);
                    event.stream_position_host_qpc_after = Some(clock_after);
                    if matches!(stream_status, ApiStatus::Ok | ApiStatus::SFalse) {
                        event.stream_position_frames = Some(stream_position);
                        event.stream_position_qpc_100ns = Some(stream_qpc);
                    }
                    if frequency_status == ApiStatus::Ok {
                        event.stream_position_frequency = Some(stream_frequency);
                    }
                    event.stream_frequency_status = Some(frequency_status);
                    event.stream_frequency_hresult = Some(frequency_code);
                    event.device_position_status = Some(device_status);
                    event.device_position_hresult = Some(device_hresult);
                    event.device_position_host_qpc_before = Some(device_before);
                    event.device_position_host_qpc_after = Some(device_after);
                    if matches!(device_status, ApiStatus::Ok | ApiStatus::SFalse) {
                        event.device_position_frames = Some(device_position);
                        event.device_position_qpc_100ns = Some(device_qpc);
                    }
                    event.get_buffer_status = Some(get_status);
                    event.get_buffer_hresult = Some(get_code);
                    event.get_buffer_host_qpc_before = Some(get_before);
                    event.get_buffer_host_qpc_after = Some(get_after);
                    event.release_buffer_status = Some(release_status);
                    event.release_buffer_hresult = release_code;
                    event.release_buffer_host_qpc_before = release_before;
                    event.release_buffer_host_qpc_after = release_after;
                    event.requested_frames = Some(frames_to_write);
                    event.released_frames = released_frames;
                    event.release_flags = Some(0);
                    event.cumulative_supplied_frames = supplied_frames;
                    log.push(event);
                }

                if post_delay_pending
                    && write_in_wakeup > 1
                    && let Some(delay) = spec.post_burst_delay_us
                {
                    post_delay_pending = false;
                    let before_delay = Instant::now();
                    thread::sleep(Duration::from_micros(delay));
                    let (now, frequency) = qpc();
                    let mut delay_event =
                        NativeProbeEvent::new(NativeEventKind::Delay, before, now, frequency);
                    delay_event.requested_delay_us = Some(delay);
                    delay_event.actual_delay_us =
                        Some(u64::try_from(before_delay.elapsed().as_micros()).unwrap_or(u64::MAX));
                    delay_event.wake_index = Some(wake_index);
                    delay_event.cumulative_supplied_frames = supplied_frames;
                    log.push(delay_event);
                }
            }

            let stop_result = client.Stop();
            let stop_status = if stop_result.is_ok() {
                ApiStatus::Ok
            } else {
                ApiStatus::Error
            };
            lifecycle_event(log, "stream-stopped", stop_status, None);
            Ok(StreamFacts {
                endpoint_name,
                endpoint_id,
                device_period_100ns: default_period.cast_unsigned(),
                minimum_period_100ns: minimum_period.cast_unsigned(),
                buffer_size_frames: buffer_size,
                clock2_availability,
                execution_error: None,
            })
        }
    }
}

#[cfg(windows)]
fn write_case_artifacts(
    spec: NativeCaseSpec,
    events: &[NativeProbeEvent],
    overflow_count: u64,
    facts: Option<&serde_json::Value>,
) -> (PathBuf, PathBuf, serde_json::Value) {
    let analysis = analyze_events(events, overflow_count);
    let (events_path, summary_path) = artifact_paths(spec.label);
    let mut event_text = String::new();
    for event in events {
        event_text.push_str(&serde_json::to_string(event).expect("event serializes"));
        event_text.push('\n');
    }
    fs::write(&events_path, event_text).expect("event artifact write");

    let summary = json!({
        "schema": "rf1118-native-wasapi-case-summary/v1",
        "case_id": CASE_ID,
        "case_label": spec.label,
        "family": spec.family,
        "iteration": spec.iteration,
        "comparison_leg": {
            "driver_kind": std::env::var("RF1118_COMPARISON_DRIVER_KIND").ok(),
            "expected_endpoint_id": std::env::var("RF1118_NATIVE_ENDPOINT_ID").ok(),
            "repo": repo_name(),
            "sha": repo_sha(),
        },
        "fixed_conditions": {
            "sample_rate": SAMPLE_RATE,
            "channels": CHANNELS,
            "format": "f32",
            "requested_buffer_frames": PERIOD_FRAMES,
            "observation_ms": OBSERVATION_MS,
            "injection_wake_index": INJECTION_WAKE_INDEX,
            "event_capacity": EVENT_CAPACITY,
            "burst_interval_threshold_ns": BURST_INTERVAL_NS,
            "drain_policy": "min(available_frames, measured_period_frames); maximum 8 chunks per wakeup; partial tail chunk recorded",
        },
        "requested_delay_us": spec.initial_delay_us,
        "post_burst_requested_delay_us": spec.post_burst_delay_us,
        "phase_offset_us": spec.phase_offset_us,
        "facts": facts,
        "event_count": events.len(),
        "event_overflow_count": overflow_count,
        "analysis": analysis,
        "cpal_raw_comparison": {
            "status": "NotRun",
            "reason": "Native probe records only WASAPI observations; see the workflow aggregate for CPAL comparison.",
        },
        "upstream_sysvad_comparison": {
            "status": "NotRun",
            "reason": "Comparison verdict is owned by the workflow aggregate.",
        },
        "observation_limits": {
            "cpal_adapter_timestamps": "NotApplicable",
            "driver_etw": "NotRun",
        },
        "interpretation_guard": "NoTrigger is not hypothesis falsification; Unsupported is an observation limitation. Values from different APIs are sequential observations, not an atomic snapshot.",
    });
    fs::write(
        &summary_path,
        serde_json::to_string_pretty(&summary).expect("summary serializes"),
    )
    .expect("summary artifact write");
    println!(
        "native_wasapi_probe_artifact: case={} events={} summary={}",
        spec.label,
        events_path.display(),
        summary_path.display()
    );
    (events_path, summary_path, summary)
}

#[cfg(windows)]
fn execute_probe() -> Result<Vec<String>, String> {
    let mut summaries = Vec::new();
    let mut saw_endpoint_absent = false;
    let mut failures = Vec::new();
    let mut cases = native_case_matrix();
    if std::env::var_os("RF1118_NATIVE_ENDPOINT_ID").is_some() {
        cases.retain(|case| matches!(case.label, "r01-control" | "r03-post8_47ms" | "r08-native"));
    }
    println!("rf1118 native case count: {}", cases.len());
    for spec in cases {
        let run = imp::run_case(spec)?;
        let facts = run.facts.as_ref().map(|fact| {
            json!({
                "endpoint_name": fact.endpoint_name,
                "endpoint_id": fact.endpoint_id,
                "device_period_100ns": fact.device_period_100ns,
                "minimum_period_100ns": fact.minimum_period_100ns,
                "buffer_size_frames": fact.buffer_size_frames,
                "iaudioclock2_availability": fact.clock2_availability,
                "execution_error": fact.execution_error,
            })
        });
        let (_, summary_path, summary) =
            write_case_artifacts(spec, &run.events, run.overflow_count, facts.as_ref());
        summaries.push(summary_path.display().to_string());
        if let Some(fact_values) = facts {
            if fact_values
                .get("execution_error")
                .and_then(|value| value.as_str())
                .is_some()
            {
                failures.push(spec.label.to_owned());
            }
            if fact_values
                .get("execution_error")
                .and_then(|value| value.as_str())
                == Some("virtual render endpoint absent")
            {
                saw_endpoint_absent = true;
            }
        }
        if let Some(analysis) = summary.get("analysis") {
            println!(
                "native case {}: trigger={:?} writes={} bursts={} qpc_regressions={} conditional={} residual_count={}",
                spec.label,
                analysis
                    .get("trigger_status")
                    .and_then(|value| serde_json::from_value::<TriggerStatus>(value.clone()).ok()),
                analysis
                    .get("write_events")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                analysis
                    .get("burst_chunk_count")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                analysis
                    .get("raw_qpc_regressions")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                analysis
                    .get("trigger_conditional_raw_qpc_regressions")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                analysis
                    .get("model_residuals")
                    .and_then(|value| value.as_array())
                    .map_or(0, Vec::len),
            );
        }
    }
    if saw_endpoint_absent {
        return Err("virtual render endpoint absent".to_owned());
    }
    if !failures.is_empty() {
        return Err(format!(
            "native case execution failures: {}",
            failures.join(",")
        ));
    }
    Ok(summaries)
}

#[test]
#[ignore = "manual EXT-L3 virtual endpoint lane; runs in virtual-audio-driver-probe workflow"]
fn native_wasapi_scheduling_probe() {
    #[cfg(not(windows))]
    {
        emit_not_run("Native WASAPI probe is Windows-only");
    }

    #[cfg(windows)]
    {
        match execute_probe() {
            Ok(summaries) => {
                let case_count = summaries.len();
                write_run_metadata(
                    CaseResult::Pass,
                    format!("{case_count} bounded native cases completed"),
                    vec![
                        format!("summary_artifacts={}", summaries.join(";")),
                        "comparison verdict is owned by the workflow aggregate".to_owned(),
                    ],
                );
            }
            Err(error) if error == "virtual render endpoint absent" => emit_not_run(&error),
            Err(error) => {
                write_run_metadata(
                    CaseResult::Fail,
                    format!("native WASAPI probe execution failure: {error}"),
                    vec!["comparison verdict is owned by the workflow aggregate".to_owned()],
                );
                panic!("native WASAPI scheduling probe failed: {error}");
            }
        }
    }
}

fn synthetic_write(
    chunk_index: u32,
    wake_index: u64,
    write_in_wakeup: u32,
    host_qpc: u64,
    stream_qpc_100ns: u64,
) -> NativeProbeEvent {
    let mut event =
        NativeProbeEvent::new(NativeEventKind::WriteChunk, host_qpc, host_qpc, 10_000_000);
    event.chunk_index = Some(chunk_index);
    event.wake_index = Some(wake_index);
    event.write_in_wakeup = Some(write_in_wakeup);
    event.get_buffer_status = Some(ApiStatus::Ok);
    event.release_buffer_status = Some(ApiStatus::Ok);
    event.get_buffer_host_qpc_before = Some(host_qpc);
    event.stream_position_qpc_100ns = Some(stream_qpc_100ns);
    event.stream_position_frames = Some(u64::from(chunk_index) * u64::from(PERIOD_FRAMES));
    event
}

#[test]
fn native_case_matrix_is_fixed_and_bounded() {
    let cases = native_case_matrix();
    assert_eq!(cases.len(), 14);
    assert_eq!(cases.iter().filter(|case| case.family == "R02").count(), 4);
    assert_eq!(cases.iter().filter(|case| case.family == "R03").count(), 4);
    assert_eq!(cases.iter().filter(|case| case.family == "R04").count(), 4);
    assert!(cases.iter().any(|case| case.family == "R01"));
    assert!(cases.iter().any(|case| case.family == "R08-native"));
    let shape = cases
        .iter()
        .map(|case| {
            (
                case.label,
                case.iteration,
                case.initial_delay_us,
                case.post_burst_delay_us,
                case.phase_offset_us,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        shape,
        vec![
            ("r01-control", 1, 0, None, 0),
            ("r02-delay15ms-iter1", 1, 15_000, None, 0),
            ("r02-delay15ms-iter2", 2, 15_000, None, 0),
            ("r02-delay25ms-iter1", 1, 25_000, None, 0),
            ("r02-delay25ms-iter2", 2, 25_000, None, 0),
            ("r03-post7ms", 1, 25_000, Some(7_000), 0),
            ("r03-post8_47ms", 1, 25_000, Some(8_470), 0),
            ("r03-post10ms", 1, 25_000, Some(10_000), 0),
            ("r03-post12ms", 1, 25_000, Some(12_000), 0),
            ("r04-phase0ms", 1, 20_000, None, 0),
            ("r04-phase2ms", 1, 22_000, None, 2_000),
            ("r04-phase5ms", 1, 25_000, None, 5_000),
            ("r04-phase8ms", 1, 28_000, None, 8_000),
            ("r08-native", 1, 0, None, 0),
        ]
    );
}

#[test]
fn native_analysis_classifies_burst_and_model_residual() {
    let events = vec![
        synthetic_write(1, 32, 1, 1_000_000, 1_000_000),
        synthetic_write(2, 32, 2, 1_000_200, 1_000_000),
        synthetic_write(3, 33, 1, 1_080_000, 1_020_000),
    ];
    let analysis = analyze_events(&events, 0);
    assert_eq!(analysis.trigger_status, TriggerStatus::Burst);
    assert_eq!(analysis.burst_chunk_count, 1);
    assert_eq!(analysis.model_residuals.len(), 1);
}

#[test]
fn native_analysis_preserves_non_burst_regression_distinction() {
    let events = vec![
        synthetic_write(1, 1, 1, 1_000_000, 1_000_000),
        synthetic_write(2, 2, 1, 1_100_000, 999_000),
        synthetic_write(3, 3, 1, 1_200_000, 1_100_000),
    ];
    let analysis = analyze_events(&events, 0);
    assert_eq!(analysis.trigger_status, TriggerStatus::NoTrigger);
    assert_eq!(analysis.raw_qpc_regressions, 1);
    assert_eq!(analysis.non_burst_raw_qpc_regressions, 1);
    assert_eq!(analysis.trigger_conditional_raw_qpc_regressions, 0);
}
