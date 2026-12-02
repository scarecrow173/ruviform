//! rf#1118 test-only CPAL/WASAPI diagnostic event capture.
//!
//! This module is not upstream CPAL functionality. It is compiled as a
//! no-op unless the `rf1118-diagnostics` feature is enabled. Even when
//! compiled, it stays inactive unless `CPAL_RF1118_DIAGNOSTICS_DIR`
//! points at a directory containing `current-case.properties`.

#[cfg(feature = "rf1118-diagnostics")]
use std::time::Duration;

#[cfg(feature = "rf1118-diagnostics")]
use std::{
    env, fs,
    fmt::Write as _,
    path::PathBuf,
    thread,
};

#[cfg(feature = "rf1118-diagnostics")]
use windows::Win32::System::Performance;

const EVENT_CAPACITY: usize = 1_024;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Timing {
    pub(crate) before: u64,
    pub(crate) after: u64,
    pub(crate) frequency: u64,
}

impl Timing {
    #[cfg(feature = "rf1118-diagnostics")]
    fn elapsed_us(self) -> u64 {
        if self.frequency == 0 || self.after < self.before {
            return 0;
        }
        let elapsed = u128::from(self.after - self.before) * 1_000_000;
        u64::try_from(elapsed / u128::from(self.frequency)).unwrap_or(u64::MAX)
    }
}

pub(crate) struct Timer {
    before: u64,
    frequency: u64,
    active: bool,
}

impl Timer {
    fn disabled() -> Self {
        Self {
            before: 0,
            frequency: 0,
            active: false,
        }
    }

    #[cfg(feature = "rf1118-diagnostics")]
    fn capture() -> Self {
        if let Some((before, frequency)) = qpc() {
            Self {
                before,
                frequency,
                active: true,
            }
        } else {
            Self::disabled()
        }
    }

    pub(crate) fn finish(self) -> Timing {
        #[cfg(feature = "rf1118-diagnostics")]
        if self.active {
            if let Some((after, frequency)) = qpc() {
                return Timing {
                    before: self.before,
                    after,
                    frequency,
                };
            }
            return Timing {
                before: self.before,
                after: self.before,
                frequency: self.frequency,
            };
        }
        let _ = self;
        Timing::default()
    }
}

#[cfg(feature = "rf1118-diagnostics")]
fn qpc() -> Option<(u64, u64)> {
    let mut frequency = 0_i64;
    let mut counter = 0_i64;
    unsafe {
        Performance::QueryPerformanceFrequency(&mut frequency).ok()?;
        Performance::QueryPerformanceCounter(&mut counter).ok()?;
    }
    (frequency > 0 && counter >= 0).then(|| (counter as u64, frequency as u64))
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CallbackRecord {
    pub(crate) process_ordinal: u64,
    pub(crate) wake_index: u64,
    pub(crate) host: Timing,
    pub(crate) padding_status: Option<&'static str>,
    pub(crate) padding_hresult: Option<i32>,
    pub(crate) padding_host: Option<Timing>,
    pub(crate) padding_frames: Option<u32>,
    pub(crate) buffer_size_frames: Option<u32>,
    pub(crate) available_frames: Option<u32>,
    pub(crate) stream_position_status: Option<&'static str>,
    pub(crate) stream_position_hresult: Option<i32>,
    pub(crate) stream_position_host: Option<Timing>,
    pub(crate) stream_position_frames: Option<u64>,
    pub(crate) stream_position_qpc_100ns: Option<u64>,
    pub(crate) stream_position_frequency: Option<u64>,
    pub(crate) device_position_status: Option<&'static str>,
    pub(crate) device_position_hresult: Option<i32>,
    pub(crate) device_position_host: Option<Timing>,
    pub(crate) device_position_frames: Option<u64>,
    pub(crate) device_position_qpc_100ns: Option<u64>,
    pub(crate) get_buffer_status: Option<&'static str>,
    pub(crate) get_buffer_hresult: Option<i32>,
    pub(crate) get_buffer_host: Option<Timing>,
    pub(crate) release_buffer_status: Option<&'static str>,
    pub(crate) release_buffer_hresult: Option<i32>,
    pub(crate) release_buffer_host: Option<Timing>,
    pub(crate) requested_frames: Option<u32>,
    pub(crate) released_frames: Option<u32>,
    pub(crate) release_flags: Option<u32>,
    pub(crate) frames_written_before: Option<u64>,
    pub(crate) frames_written_after: Option<u64>,
    pub(crate) callback_timestamp_seconds: Option<u64>,
    pub(crate) callback_timestamp_subsec_nanos: Option<u32>,
    pub(crate) callback_timestamp_nanoseconds: Option<u128>,
    pub(crate) playback_timestamp_seconds: Option<u64>,
    pub(crate) playback_timestamp_subsec_nanos: Option<u32>,
    pub(crate) playback_timestamp_nanoseconds: Option<u128>,
    pub(crate) consumed_nanos: Option<u128>,
    pub(crate) written_nanos: Option<u128>,
    pub(crate) buffered_nanos: Option<u64>,
    pub(crate) stream_latency_nanos: Option<u64>,
    pub(crate) data_callback_host: Option<Timing>,
    pub(crate) outcome: Option<&'static str>,
    pub(crate) error_message: Option<String>,
}

pub(crate) struct OutputDiagnostics {
    #[cfg(feature = "rf1118-diagnostics")]
    active: Option<ActiveDiagnostics>,
}

impl OutputDiagnostics {
    pub(crate) fn disabled() -> Self {
        #[cfg(feature = "rf1118-diagnostics")]
        {
            Self { active: None }
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        {
            Self {}
        }
    }

    pub(crate) fn load() -> Self {
        #[cfg(feature = "rf1118-diagnostics")]
        {
            let active = ActiveDiagnostics::load();
            let mut this = Self { active };
            if this.enabled() {
                this.lifecycle("diagnostics-enabled", "ok", None);
            }
            return this;
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        {
            Self {}
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        #[cfg(feature = "rf1118-diagnostics")]
        {
            self.active.is_some()
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        {
            let _ = self;
            false
        }
    }

    pub(crate) fn timer(&self) -> Timer {
        #[cfg(feature = "rf1118-diagnostics")]
        if self.active.is_some() {
            return Timer::capture();
        }
        let _ = self;
        Timer::disabled()
    }

    pub(crate) fn lifecycle(
        &mut self,
        lifecycle: &str,
        status: &'static str,
        detail: Option<&str>,
    ) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            active.lifecycle(lifecycle, status, detail);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = (lifecycle, status, detail);
    }

    pub(crate) fn record_command(
        &mut self,
        command: &'static str,
        timing: Timing,
        status: &'static str,
    ) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            active.record_command(command, timing, status);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = (command, timing, status);
    }

    pub(crate) fn record_wait(
        &mut self,
        timing: Timing,
        result: &'static str,
        handle_index: Option<usize>,
        wait_class: &'static str,
    ) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            active.record_wait(timing, result, handle_index, wait_class);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = (timing, result, handle_index, wait_class);
    }

    pub(crate) fn record_clock2_availability(&mut self, availability: &'static str) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            active.record_clock2_availability(availability);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = availability;
    }

    pub(crate) fn maybe_initial_delay(&mut self, wake_index: u64) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            active.maybe_initial_delay(wake_index);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = wake_index;
    }

    pub(crate) fn maybe_post_burst_delay(&mut self, wake_index: u64) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            active.maybe_post_burst_delay(wake_index);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = wake_index;
    }

    pub(crate) fn begin_process(&mut self, wake_index: u64) -> CallbackRecord {
        #[cfg(feature = "rf1118-diagnostics")]
        if self.active.is_some() {
            let host = Timer::capture().finish();
            let active = self.active.as_mut().expect("checked above");
            active.process_ordinal += 1;
            return CallbackRecord {
                process_ordinal: active.process_ordinal,
                wake_index,
                host,
                ..CallbackRecord::default()
            };
        }
        let _ = wake_index;
        CallbackRecord::default()
    }

    pub(crate) fn finish_process(
        &mut self,
        mut record: CallbackRecord,
        result: &Result<(), crate::Error>,
    ) {
        #[cfg(feature = "rf1118-diagnostics")]
        if let Some(active) = self.active.as_mut() {
            if record.outcome.is_none() {
                record.outcome = Some(if result.is_ok() { "completed" } else { "error" });
            }
            if let Err(error) = result {
                record.error_message = Some(error.to_string());
            }
            active.finish_process(record);
        }
        #[cfg(not(feature = "rf1118-diagnostics"))]
        let _ = (record, result);
    }
}

#[cfg(feature = "rf1118-diagnostics")]
struct DiagnosticsConfig {
    case_label: String,
    output_path: PathBuf,
    initial_delay_us: u64,
    post_burst_delay_us: Option<u64>,
    injection_wake_index: u64,
}

#[cfg(feature = "rf1118-diagnostics")]
struct ActiveDiagnostics {
    config: DiagnosticsConfig,
    events: Vec<String>,
    overflow_count: u64,
    seq: u64,
    process_ordinal: u64,
    initial_delay_injected: bool,
    post_burst_delay_pending: bool,
}

#[cfg(feature = "rf1118-diagnostics")]
impl ActiveDiagnostics {
    fn load() -> Option<Self> {
        let config = load_config()?;
        Some(Self {
            config,
            events: Vec::with_capacity(EVENT_CAPACITY),
            overflow_count: 0,
            seq: 0,
            process_ordinal: 0,
            initial_delay_injected: false,
            post_burst_delay_pending: false,
        })
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn push_event(&mut self, json: String) {
        if self.events.len() < EVENT_CAPACITY {
            self.events.push(json);
        } else {
            self.overflow_count += 1;
        }
    }

    fn lifecycle(&mut self, lifecycle: &str, status: &'static str, detail: Option<&str>) {
        let seq = self.next_seq();
        let timing = Timer::capture().finish();
        let mut writer = JsonWriter::new();
        writer.field_u64("seq", seq);
        writer.field_str("kind", "lifecycle");
        writer.field_str("case_label", &self.config.case_label);
        writer.field_str("lifecycle", lifecycle);
        writer.field_str("status", status);
        if let Some(detail) = detail {
            writer.field_str("detail", detail);
        }
        write_timing(&mut writer, "host", timing);
        self.push_event(writer.finish());
    }

    fn record_command(&mut self, command: &'static str, timing: Timing, status: &'static str) {
        let seq = self.next_seq();
        let mut writer = JsonWriter::new();
        writer.field_u64("seq", seq);
        writer.field_str("kind", "command");
        writer.field_str("case_label", &self.config.case_label);
        writer.field_str("command", command);
        writer.field_str("status", status);
        write_timing(&mut writer, "host", timing);
        self.push_event(writer.finish());
    }

    fn record_wait(
        &mut self,
        timing: Timing,
        result: &'static str,
        handle_index: Option<usize>,
        wait_class: &'static str,
    ) {
        let seq = self.next_seq();
        let mut writer = JsonWriter::new();
        writer.field_u64("seq", seq);
        writer.field_str("kind", "wait");
        writer.field_str("case_label", &self.config.case_label);
        writer.field_str("wait_result", result);
        writer.field_str("wait_class", wait_class);
        if let Some(index) = handle_index {
            writer.field_u64("handle_index", index as u64);
        }
        write_timing(&mut writer, "host", timing);
        self.push_event(writer.finish());
    }

    fn record_clock2_availability(&mut self, availability: &'static str) {
        let seq = self.next_seq();
        let mut writer = JsonWriter::new();
        writer.field_u64("seq", seq);
        writer.field_str("kind", "clock2_availability");
        writer.field_str("case_label", &self.config.case_label);
        writer.field_str("availability", availability);
        self.push_event(writer.finish());
    }

    fn maybe_initial_delay(&mut self, wake_index: u64) {
        if self.initial_delay_injected
            || wake_index != self.config.injection_wake_index
            || self.config.initial_delay_us == 0
        {
            return;
        }
        self.initial_delay_injected = true;
        let before = Timer::capture();
        thread::sleep(Duration::from_micros(self.config.initial_delay_us));
        let timing = before.finish();
        self.record_delay("initial", wake_index, self.config.initial_delay_us, timing);
        self.post_burst_delay_pending = self.config.post_burst_delay_us.is_some();
    }

    fn maybe_post_burst_delay(&mut self, wake_index: u64) {
        if !self.post_burst_delay_pending {
            return;
        }
        self.post_burst_delay_pending = false;
        let Some(delay) = self.config.post_burst_delay_us else {
            return;
        };
        let before = Timer::capture();
        thread::sleep(Duration::from_micros(delay));
        let timing = before.finish();
        self.record_delay("post_burst", wake_index, delay, timing);
    }

    fn record_delay(&mut self, kind: &'static str, wake_index: u64, requested: u64, timing: Timing) {
        let seq = self.next_seq();
        let mut writer = JsonWriter::new();
        writer.field_u64("seq", seq);
        writer.field_str("kind", "delay");
        writer.field_str("case_label", &self.config.case_label);
        writer.field_str("delay_kind", kind);
        writer.field_u64("wake_index", wake_index);
        writer.field_u64("requested_delay_us", requested);
        writer.field_u64("actual_delay_us", timing.elapsed_us());
        write_timing(&mut writer, "host", timing);
        self.push_event(writer.finish());
    }

    fn finish_process(&mut self, record: CallbackRecord) {
        let seq = self.next_seq();
        let json = record_to_json(&record, seq, &self.config.case_label);
        self.push_event(json);
    }
}

#[cfg(feature = "rf1118-diagnostics")]
impl Drop for ActiveDiagnostics {
    fn drop(&mut self) {
        if self.overflow_count > 0 {
            let seq = self.next_seq();
            let mut writer = JsonWriter::new();
            writer.field_u64("seq", seq);
            writer.field_str("kind", "diagnostics-overflow");
            writer.field_str("case_label", &self.config.case_label);
            writer.field_u64("overflow_count", self.overflow_count);
            writer.field_u64("event_capacity", EVENT_CAPACITY as u64);
            self.push_event(writer.finish());
        }
        self.lifecycle("diagnostics-flush", "ok", None);
        let mut text = String::new();
        for event in &self.events {
            text.push_str(event);
            text.push('\n');
        }
        let _ = fs::write(&self.config.output_path, text);
    }
}

#[cfg(feature = "rf1118-diagnostics")]
fn load_config() -> Option<DiagnosticsConfig> {
    let dir = env::var_os("CPAL_RF1118_DIAGNOSTICS_DIR")?;
    let path = PathBuf::from(dir).join("current-case.properties");
    let text = fs::read_to_string(path).ok()?;
    let mut case_label = None;
    let mut output_path = None;
    let mut initial_delay_us = 0_u64;
    let mut post_burst_delay_us = None;
    let mut injection_wake_index = 32_u64;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "case_label" => case_label = Some(value.to_owned()),
            "output_path" => output_path = Some(PathBuf::from(value)),
            "initial_delay_us" => initial_delay_us = value.parse().ok()?,
            "post_burst_delay_us" => {
                post_burst_delay_us = if value.is_empty() {
                    None
                } else {
                    Some(value.parse().ok()?)
                };
            }
            "injection_wake_index" => injection_wake_index = value.parse().ok()?,
            _ => {}
        }
    }
    Some(DiagnosticsConfig {
        case_label: case_label?,
        output_path: output_path?,
        initial_delay_us,
        post_burst_delay_us,
        injection_wake_index,
    })
}

#[cfg(feature = "rf1118-diagnostics")]
struct JsonWriter {
    text: String,
    first: bool,
}

#[cfg(feature = "rf1118-diagnostics")]
impl JsonWriter {
    fn new() -> Self {
        Self {
            text: String::from("{"),
            first: true,
        }
    }

    fn key(&mut self, key: &str) {
        if !self.first {
            self.text.push(',');
        }
        self.first = false;
        write_json_string(&mut self.text, key);
        self.text.push(':');
    }

    fn field_str(&mut self, key: &str, value: &str) {
        self.key(key);
        write_json_string(&mut self.text, value);
    }

    fn field_u64(&mut self, key: &str, value: u64) {
        self.key(key);
        write!(self.text, "{value}").expect("json number write");
    }

    fn field_i32(&mut self, key: &str, value: i32) {
        self.key(key);
        write!(self.text, "{value}").expect("json number write");
    }

    fn field_u32(&mut self, key: &str, value: u32) {
        self.key(key);
        write!(self.text, "{value}").expect("json number write");
    }

    fn field_u128(&mut self, key: &str, value: u128) {
        self.key(key);
        write!(self.text, "{value}").expect("json number write");
    }

    fn finish(mut self) -> String {
        self.text.push('}');
        self.text
    }
}

#[cfg(feature = "rf1118-diagnostics")]
fn write_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < ' ' => {
                write!(out, "\\u{:04x}", ch as u32).expect("json escape write");
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}


#[cfg(feature = "rf1118-diagnostics")]
fn write_timing(writer: &mut JsonWriter, prefix: &str, timing: Timing) {
    writer.field_u64(&format!("{prefix}_qpc_before"), timing.before);
    writer.field_u64(&format!("{prefix}_qpc_after"), timing.after);
    writer.field_u64(&format!("{prefix}_qpc_frequency"), timing.frequency);
}

#[cfg(feature = "rf1118-diagnostics")]
fn write_opt_timing(writer: &mut JsonWriter, prefix: &str, timing: Option<Timing>) {
    if let Some(timing) = timing {
        write_timing(writer, prefix, timing);
    }
}

#[cfg(feature = "rf1118-diagnostics")]
fn record_to_json(record: &CallbackRecord, seq: u64, case_label: &str) -> String {
    let mut writer = JsonWriter::new();
    writer.field_u64("seq", seq);
    writer.field_str("kind", "output_callback");
    writer.field_str("case_label", case_label);
    writer.field_u64("process_ordinal", record.process_ordinal);
    writer.field_u64("wake_index", record.wake_index);
    write_timing(&mut writer, "host", record.host);

    macro_rules! str_field {
        ($name:literal, $value:expr) => {
            if let Some(value) = $value {
                writer.field_str($name, value);
            }
        };
    }
    macro_rules! u64_field {
        ($name:literal, $value:expr) => {
            if let Some(value) = $value {
                writer.field_u64($name, value);
            }
        };
    }
    macro_rules! u32_field {
        ($name:literal, $value:expr) => {
            if let Some(value) = $value {
                writer.field_u32($name, value);
            }
        };
    }
    macro_rules! i32_field {
        ($name:literal, $value:expr) => {
            if let Some(value) = $value {
                writer.field_i32($name, value);
            }
        };
    }
    macro_rules! u128_field {
        ($name:literal, $value:expr) => {
            if let Some(value) = $value {
                writer.field_u128($name, value);
            }
        };
    }

    str_field!("padding_status", record.padding_status);
    i32_field!("padding_hresult", record.padding_hresult);
    write_opt_timing(&mut writer, "padding_host", record.padding_host);
    u32_field!("padding_frames", record.padding_frames);
    u32_field!("buffer_size_frames", record.buffer_size_frames);
    u32_field!("available_frames", record.available_frames);

    str_field!("stream_position_status", record.stream_position_status);
    i32_field!("stream_position_hresult", record.stream_position_hresult);
    write_opt_timing(&mut writer, "stream_position_host", record.stream_position_host);
    u64_field!("stream_position_frames", record.stream_position_frames);
    u64_field!(
        "stream_position_qpc_100ns",
        record.stream_position_qpc_100ns
    );
    u64_field!(
        "stream_position_frequency",
        record.stream_position_frequency
    );

    str_field!("device_position_status", record.device_position_status);
    i32_field!("device_position_hresult", record.device_position_hresult);
    write_opt_timing(&mut writer, "device_position_host", record.device_position_host);
    u64_field!("device_position_frames", record.device_position_frames);
    u64_field!(
        "device_position_qpc_100ns",
        record.device_position_qpc_100ns
    );

    str_field!("get_buffer_status", record.get_buffer_status);
    i32_field!("get_buffer_hresult", record.get_buffer_hresult);
    write_opt_timing(&mut writer, "get_buffer_host", record.get_buffer_host);
    str_field!("release_buffer_status", record.release_buffer_status);
    i32_field!("release_buffer_hresult", record.release_buffer_hresult);
    write_opt_timing(&mut writer, "release_buffer_host", record.release_buffer_host);
    u32_field!("requested_frames", record.requested_frames);
    u32_field!("released_frames", record.released_frames);
    u32_field!("release_flags", record.release_flags);
    u64_field!("frames_written_before", record.frames_written_before);
    u64_field!("frames_written_after", record.frames_written_after);
    u64_field!("cumulative_supplied_frames", record.frames_written_after);

    u64_field!(
        "callback_timestamp_seconds",
        record.callback_timestamp_seconds
    );
    u32_field!(
        "callback_timestamp_subsec_nanos",
        record.callback_timestamp_subsec_nanos
    );
    u128_field!(
        "callback_timestamp_nanoseconds",
        record.callback_timestamp_nanoseconds
    );
    u64_field!(
        "playback_timestamp_seconds",
        record.playback_timestamp_seconds
    );
    u32_field!(
        "playback_timestamp_subsec_nanos",
        record.playback_timestamp_subsec_nanos
    );
    u128_field!(
        "playback_timestamp_nanoseconds",
        record.playback_timestamp_nanoseconds
    );
    u128_field!("consumed_nanos", record.consumed_nanos);
    u128_field!("written_nanos", record.written_nanos);
    u64_field!("buffered_nanos", record.buffered_nanos);
    u64_field!("stream_latency_nanos", record.stream_latency_nanos);
    write_opt_timing(&mut writer, "data_callback_host", record.data_callback_host);

    str_field!("outcome", record.outcome);
    if let Some(error) = &record.error_message {
        writer.field_str("error_message", error);
    }
    writer.finish()
}
