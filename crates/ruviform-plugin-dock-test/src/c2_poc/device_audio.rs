//! RF #1242: opt-in shared-mode WASAPI render probe. The render loop is
//! event-driven; the existing paced C4.1 worker is not the device oracle.
//! A separate ETW trace and a positive detector control are mandatory.
//! The bounded samples below never claim that silence from the driver
//! means zero underruns. The device receives *only* validated tiny signals.
use crate::dock_device_signal::{RATE, WARMUP, Window, deadline, matches, sample, stamp, token};
use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
use ruviform_plugin_core::{EventList, HostInput, HostOutput, ProcessStatus};
use ruviform_plugin_host::{
    PluginEndpoint, ProcessOutcomeProvenance, ProcessOutcomeSubstitution,
    ProcessOutcomeUnobservability,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE_ACTIVE,
    IAudioClient3, IAudioClock, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateGuid, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{GUID, Interface, w};

type Endpoints = (PluginEndpoint, Option<PluginEndpoint>);
type Completed = Result<(PluginEndpoint, Option<PluginEndpoint>, Value), String>;

#[derive(Clone, Copy)]
struct MixFields {
    rate: u32,
    channels: u16,
    bits: u16,
    block: u16,
    tag: u16,
    float: bool,
}

fn mix_fields(format: *const WAVEFORMATEX) -> Result<MixFields, String> {
    // SAFETY: WASAPI owns the format allocation for the enclosing `Format`
    // guard. Packed scalar fields are copied before use, never borrowed.
    unsafe {
        let f = format.as_ref().ok_or("missing WASAPI format")?;
        let (rate, channels, bits, block, tag, size) = (
            f.nSamplesPerSec,
            f.nChannels,
            f.wBitsPerSample,
            f.nBlockAlign,
            f.wFormatTag,
            f.cbSize,
        );
        let ieee_float = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
        let extensible_float = tag == 0xfffe && size >= 22 && {
            let subtype = std::ptr::read_unaligned(
                &raw const (*format.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat,
            );
            subtype == ieee_float
        };
        Ok(MixFields {
            rate,
            channels,
            bits,
            block,
            tag,
            float: tag == 3 || extensible_float,
        })
    }
}

struct EndpointProbe {
    client: IAudioClient3,
    endpoint_id: String,
    endpoint_hash: String,
    default: bool,
    compatible: bool,
    mix: MixFields,
}

/// Enumerates active render endpoints without changing any device setting.
/// The endpoint ids stay in memory only for deterministic ordering; evidence
/// records hashes rather than machine-specific endpoint paths.
unsafe fn active_render_endpoints() -> Result<Vec<EndpointProbe>, String> {
    // SAFETY: the caller has initialized this thread's COM apartment. Every
    // interface remains inside this synchronous enumeration.
    unsafe {
        let err = |e: windows::core::Error| format!("WASAPI endpoint enumeration: {e}");
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(err)?;
        let collection = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(err)?;
        let count = collection.GetCount().map_err(err)?;
        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|device| device.GetId().ok())
            .and_then(|id| {
                let value = id.to_string().ok();
                CoTaskMemFree(Some(id.0.cast()));
                value
            });
        let mut probes = Vec::new();
        for index in 0..count {
            let device: IMMDevice = collection.Item(index).map_err(err)?;
            let id = device.GetId().map_err(err)?;
            let endpoint_id = id.to_string().map_err(|_| "invalid endpoint id")?;
            CoTaskMemFree(Some(id.0.cast()));
            let client: IAudioClient3 = device.Activate(CLSCTX_ALL, None).map_err(err)?;
            let format = Format(client.GetMixFormat().map_err(err)?);
            let mix = mix_fields(format.0)?;
            let compatible = mix.rate == RATE
                && mix.channels == 2
                && mix.bits == 32
                && mix.block == 8
                && mix.float;
            probes.push(EndpointProbe {
                client,
                endpoint_hash: format!("{:x}", Sha256::digest(endpoint_id.as_bytes())),
                default: Some(&endpoint_id) == default_id.as_ref(),
                compatible,
                mix,
                endpoint_id,
            });
        }
        probes.sort_by(|a, b| a.endpoint_id.cmp(&b.endpoint_id));
        Ok(probes)
    }
}

fn endpoint_row(probe: &EndpointProbe) -> Value {
    json!({
        "endpoint_hash":probe.endpoint_hash,
        "default":probe.default,
        "rate":probe.mix.rate,
        "channels":probe.mix.channels,
        "bits":probe.mix.bits,
        "block_align":probe.mix.block,
        "format_tag":format!("{:#x}", probe.mix.tag),
        "ieee_float":probe.mix.float,
        "rf1733_compatible":probe.compatible,
    })
}

/// Inventories active render endpoints and their current shared-mode mix
/// formats. This is diagnostic evidence only; it does not mutate device
/// settings.
pub(crate) fn render_inventory() -> Result<Value, String> {
    // SAFETY: a private COM apartment owns every interface until the end of
    // this synchronous inventory. No interface or format pointer escapes.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let _apartment = Apartment;
    let probes = unsafe { active_render_endpoints() }?;
    Ok(json!({
        "kind":"wasapi-render-inventory",
        "selection_rule":"default compatible endpoint, else first compatible active endpoint ordered by endpoint id",
        "endpoints":probes.iter().map(endpoint_row).collect::<Vec<_>>(),
    }))
}

#[derive(Clone, Copy)]
enum Span {
    Comparison(u32),
    PopupInput,
}

pub(crate) struct DeviceArm {
    cancel: Arc<AtomicBool>,
    start: Arc<AtomicU64>,
    worker: Option<JoinHandle<Result<(Endpoints, Trace), String>>>,
    path: PathBuf,
}

impl DeviceArm {
    /// Independent, bounded WASAPI client for the controllable pair lane.
    pub(super) fn start_isolation(
        endpoint: PluginEndpoint,
        replacement: bool,
        path: PathBuf,
    ) -> Result<Self, String> {
        Self::start_with_pattern(
            endpoint,
            None,
            Span::Comparison(60),
            path,
            Pattern::isolation(replacement),
        )
    }

    pub(crate) fn start(
        endpoint: PluginEndpoint,
        sibling: Option<PluginEndpoint>,
        seconds: u32,
        path: PathBuf,
    ) -> Result<Self, String> {
        if !matches!(seconds, 60 | 1800) {
            return Err("WASAPI comparison needs 60 or 1800 seconds".into());
        }
        Self::start_with_pattern(
            endpoint,
            sibling,
            Span::Comparison(seconds),
            path,
            Pattern::default(),
        )
    }

    pub(super) fn start_for_popups(
        endpoint: PluginEndpoint,
        path: PathBuf,
    ) -> Result<Self, String> {
        Self::start_with_pattern(endpoint, None, Span::PopupInput, path, Pattern::default())
    }

    fn start_with_pattern(
        endpoint: PluginEndpoint,
        sibling: Option<PluginEndpoint>,
        span: Span,
        path: PathBuf,
        pattern: Pattern,
    ) -> Result<Self, String> {
        if path.exists() {
            return Err("WASAPI needs a fresh sample file".into());
        }
        let ready = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let started = ready.clone();
        let stop = cancel.clone();
        let worker = thread::Builder::new()
            .name("c4-wasapi".to_owned())
            .spawn(move || {
                let mut legs = (endpoint, sibling);
                let trace = collect(&mut legs, span, &started, &stop, pattern)?;
                Ok((legs, trace))
            })
            .map_err(|e| e.to_string())?;
        let arm = Self {
            cancel,
            worker: Some(worker),
            start: ready,
            path,
        };
        let timeout = Instant::now() + Duration::from_secs(5);
        while arm.start_qpc() == 0 {
            if arm.is_finished() {
                return Err(arm
                    .stop()
                    .err()
                    .unwrap_or_else(|| "stream stopped at startup".into()));
            }
            if Instant::now() >= timeout {
                arm.cancel();
                return Err("WASAPI open or warm-up timed out".into());
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(arm)
    }

    pub(crate) fn start_qpc(&self) -> u64 {
        self.start.load(Ordering::Acquire)
    }

    // Invoked separately, after all measurement arms, only if explicitly
    // enabled. Do not import this stream's glitch into any measured arm.
    pub(crate) fn control() -> Result<Value, String> {
        let limit = Instant::now() + Duration::from_secs(5);
        let worker = thread::Builder::new()
            .name("c4-etw-control".to_owned())
            .spawn(move || detector_control(limit))
            .map_err(|e| e.to_string())?;
        while !worker.is_finished() {
            if Instant::now() >= limit {
                return Err("WASAPI detector control timed out".into());
            }
            thread::sleep(Duration::from_millis(1));
        }
        worker.join().map_err(|_| "detector control panic")?
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub(crate) fn stop(mut self) -> Completed {
        let timeout = Instant::now() + Duration::from_secs(3);
        while !self.is_finished() {
            if Instant::now() >= timeout {
                self.cancel();
                return Err("WASAPI render join timed out".into());
            }
            thread::sleep(Duration::from_millis(1));
        }
        let ((primary, sibling), trace) = self
            .worker
            .take()
            .ok_or("worker missing")?
            .join()
            .map_err(|_| "WASAPI panic")??;
        let report = trace
            .write(&self.path, sibling.is_some())
            .map_err(|e| e.to_string())?;
        Ok((primary, sibling, report))
    }
}

impl Drop for DeviceArm {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default, Clone, Copy)]
enum Status {
    #[default]
    Missing,
    Dropped,
    Observed,
    Mismatch,
}

#[derive(Default, Clone, Copy)]
struct Row {
    submitted: u64,
    start: u64,
    end: u64,
    deadline: u64,
    position: u64,
    position_qpc: u64,
    padding: u32,
    frames: u32,
    legs: [Status; 2],
}

#[derive(Clone, Copy, Default)]
struct Pattern {
    offset: u32,
}
impl Pattern {
    fn isolation(replacement: bool) -> Self {
        // Two nonoverlapping short-window ordinal ranges. The opposite
        // polarity also distinguishes both independent sessions from B.
        Self {
            offset: if replacement { 96_000 } else { 48_000 },
        }
    }

    fn alternate(self) -> bool {
        self.offset != 0
    }
}

struct Trace {
    pattern: Pattern,
    rows: Vec<Row>,
    info: Value,
    problem: Option<&'static str>,
}

impl Trace {
    // Only serialise after the entire capture + stream shutdown, outside RT.
    fn write(mut self, path: &std::path::Path, pair: bool) -> std::io::Result<Value> {
        let mut hash = Sha256::new();
        let mut file = BufWriter::new(File::create_new(path)?);
        let mut buf = Vec::with_capacity(1024);
        let mut ticks = Vec::with_capacity(self.rows.len());
        let mut late = 0_u64;
        let routes = if pair { 2 } else { 1 };
        let mut counts = [[0_u64; 3]; 2];
        for (seq, r) in self.rows.iter().enumerate() {
            ticks.push(r.end.saturating_sub(r.start));
            late += u64::from(r.end > r.deadline);
            let legs: Vec<_> = r
                .legs
                .iter()
                .take(routes)
                .enumerate()
                .map(|(i, s)| {
                    let route = if self.pattern.alternate() {
                        "isolation"
                    } else if i == 0 {
                        "primary"
                    } else {
                        "sibling"
                    };
                    let status = match s {
                        Status::Observed => {
                            counts[i][0] += 1;
                            "Observed"
                        }
                        Status::Dropped => {
                            counts[i][1] += 1;
                            "SubmitDropped"
                        }
                        Status::Missing => {
                            counts[i][2] += 1;
                            "Missing"
                        }
                        Status::Mismatch => "SignalMismatch",
                    };
                    let block = seq + WARMUP as usize + self.pattern.offset as usize;
                    json!({"status":status,"stimulus":route,"stimulus_block":block,
                    "output":matches!(s,Status::Observed).then_some(route),
                    "output_block":matches!(s,Status::Observed).then_some(block-2)})
                })
                .collect();
            buf.clear();
            serde_json::to_writer(
                &mut buf,
                &json!({
                    "seq":seq,"frames":r.frames,"submitted":r.submitted,
                    "start_qpc":r.start,"end_qpc":r.end,"deadline_qpc":r.deadline,
                    "position":r.position,"position_qpc":r.position_qpc,"padding":r.padding,
                    "legs":legs
                }),
            )?;
            buf.push(b'\n');
            file.write_all(&buf)?;
            hash.update(&buf);
        }
        file.flush()?;
        if self.pattern.alternate() {
            self.info["signal_offset"] = json!(self.pattern.offset);
        }
        self.info["samples_file"] = json!(path.file_name().and_then(|s| s.to_str()));
        self.info["samples_sha256"] = json!(format!("{:x}", hash.finalize()));
        let legs: Vec<_> = counts[..routes]
            .iter()
            .map(|c| {
                json!({
                    "Observed":c[0],"SubmitDropped":c[1],"Missing":c[2]
                })
            })
            .collect();
        self.info["acquisition"] = json!({
            "callback_ticks":crate::dock_bench::quantiles(&mut ticks),"late":late,"legs":legs
        });
        self.info["sample_count"] = json!(self.rows.len());
        self.info["epoch_qpc"] = json!(self.rows.first().map(|r| r.position_qpc));
        self.info["epoch_frame"] = json!(self.rows.first().map(|r| r.position));
        self.info["reason"] = json!(self.problem);
        self.info["complete"] = json!(self.problem.is_none() && !self.rows.is_empty());
        Ok(self.info)
    }
}

// Each block ends with ReleaseBuffer on the same worker thread. Construct
// views directly over bounded arrays, not over shared mutable storage.
fn render_leg(
    endpoint: &mut PluginEndpoint,
    sibling: bool,
    block: u32,
    offset: u32,
    dst: &mut [f32],
) -> Result<Status, &'static str> {
    let n = dst.len() / 2;
    let level = token(sibling, block + offset);
    let mut left = [0_f32; 512];
    let mut right = [0_f32; 512];
    for i in 0..n {
        left[i] = sample(level, n, i);
        right[i] = -left[i];
    }
    let input_channels = [&left[..n], &right[..n]];
    let input = PlanarBufferView::new(&input_channels).map_err(|_| "input view")?;
    let mut out_l = [0_f32; 512];
    let mut out_r = [0_f32; 512];
    let mut output_channels = [&mut out_l[..n], &mut out_r[..n]];
    let mut output = PlanarBufferViewMut::new(&mut output_channels).map_err(|_| "output view")?;
    let reply = endpoint
        .process_with_provenance(
            &[HostInput(&input)],
            &mut [HostOutput(&mut output)],
            EventList::empty(u32::try_from(n).map_err(|_| "frames")?),
            None,
        )
        .map_err(|_| "endpoint processing failed")?;
    if reply.result.status != ProcessStatus::Continue {
        return Err("endpoint stopped");
    }
    match reply.provenance {
        ProcessOutcomeProvenance::Observed => {
            if block < WARMUP {
                return Ok(Status::Observed);
            }
            if !matches(sibling, block + offset, &out_l[..n], &out_r[..n]) {
                return Ok(Status::Mismatch);
            }
            for (i, stereo) in dst.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                stereo[0] += out_l[i];
                stereo[1] += out_r[i];
            }
            Ok(Status::Observed)
        }
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped) => {
            Ok(Status::Dropped)
        }
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup)
            if block < WARMUP =>
        {
            Ok(Status::Missing)
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing) => {
            Ok(Status::Missing)
        }
        _ => Err("unexpected endpoint provenance"),
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: matched successful CoInitializeEx, same worker thread.
        unsafe { CoUninitialize() }
    }
}
struct Event(HANDLE);
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: unique event handle, after the audio client is dropped.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
struct AudioTask(HANDLE);
impl Drop for AudioTask {
    fn drop(&mut self) {
        // SAFETY: valid task registered on this thread, reverted once.
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}
struct Format(*mut WAVEFORMATEX);
impl Drop for Format {
    fn drop(&mut self) {
        // SAFETY: WASAPI returns its format buffers via the COM allocator.
        unsafe {
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}
impl Format {
    fn validate(&self) -> Result<(), String> {
        let mix = mix_fields(self.0)?;
        if mix.rate != RATE || mix.channels != 2 || mix.block != 8 || mix.bits != 32 {
            return Err(format!(
                "requires 48 kHz stereo f32 shared device; mix is {} Hz, {} channels, {} bits, block {}, tag {:#x}",
                mix.rate, mix.channels, mix.bits, mix.block, mix.tag
            ));
        }
        if !mix.float {
            return Err("requires IEEE float PCM".into());
        }
        Ok(())
    }
}

struct Session {
    pattern: Pattern,
    client: IAudioClient3,
    render: IAudioRenderClient,
    clock: IAudioClock,
    event: Event,
    capacity: u32,
    frames: u32,
    qpc_hz: u64,
    clock_hz: u64,
}

impl Session {
    fn open(pattern: Pattern) -> Result<(Self, Value), String> {
        // SAFETY: all interfaces and task allocations are acquired and
        // released in the same initialized apartment. Never export handles.
        unsafe {
            let err = |e: windows::core::Error| format!("WASAPI setup: {e}");
            let event = Event(CreateEventW(None, false, false, None).map_err(err)?);
            let mut probes = active_render_endpoints()?;
            let endpoint_count = probes.len();
            let selected = probes
                .iter()
                .position(|probe| probe.default && probe.compatible)
                .map(|index| (index, "default-compatible"))
                .or_else(|| {
                    probes
                        .iter()
                        .position(|probe| probe.compatible)
                        .map(|index| (index, "first-compatible-active-endpoint-id-order"))
                });
            let Some((selected, selection_rule)) = selected else {
                let mixes = probes
                    .iter()
                    .map(|probe| {
                        format!(
                            "{}: {} Hz/{} ch/{} bits/tag {:#x}",
                            probe.endpoint_hash,
                            probe.mix.rate,
                            probe.mix.channels,
                            probe.mix.bits,
                            probe.mix.tag
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(format!(
                    "requires 48 kHz stereo f32 shared render endpoint; active endpoints: {mixes}"
                ));
            };
            let probe = probes.remove(selected);
            let client = probe.client;
            let format = Format(client.GetMixFormat().map_err(err)?);
            format.validate()?;
            let (mut default, mut step, mut min, mut max) = (0, 0, 0, 0);
            client
                .GetSharedModeEnginePeriod(
                    format.0,
                    &raw mut default,
                    &raw mut step,
                    &raw mut min,
                    &raw mut max,
                )
                .map_err(err)?;
            let requested = (256u32..=512)
                .filter(|&n| step != 0 && n.is_multiple_of(step) && n >= min && n <= max)
                .min_by_key(|&n| n.abs_diff(default))
                .ok_or("no supported shared period in 256..512 frames")?;
            let guid = CoCreateGuid().map_err(err)?;
            client
                .InitializeSharedAudioStream(
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    requested,
                    format.0,
                    Some(&raw const guid),
                )
                .map_err(err)?;
            let mut actual = std::ptr::null_mut();
            let mut frames = 0;
            client
                .GetCurrentSharedModeEnginePeriod(&raw mut actual, &raw mut frames)
                .map_err(err)?;
            let actual = Format(actual);
            actual.validate()?;
            let capacity = client.GetBufferSize().map_err(err)?;
            if frames != requested || capacity < frames {
                return Err("unexpected shared engine geometry".into());
            }
            client.SetEventHandle(event.0).map_err(err)?;
            let render: IAudioRenderClient = client.GetService().map_err(err)?;
            let clock: IAudioClock = client.GetService().map_err(err)?;
            let clock_hz = clock.GetFrequency().map_err(err)?;
            let mut freq = 0;
            QueryPerformanceFrequency(&raw mut freq).map_err(err)?;
            let qpc_hz = u64::try_from(freq).map_err(|_| "negative QPC frequency")?;
            if clock_hz == 0 || qpc_hz == 0 {
                return Err("missing clock rate".into());
            }
            let info = json!({"backend":"wasapi-shared","rate":RATE,"channels":2,"host_pid":std::process::id(),
                "session_guid":format!("{guid:?}"),"endpoint_hash":probe.endpoint_hash,
                "endpoint_default":probe.default,"endpoint_selection":selection_rule,
                "active_render_endpoints":endpoint_count,"requested_frames":requested,
                "buffer_frames":capacity,"period_frames":frames,"warmup":WARMUP,
                "clock_hz":clock_hz,"qpc_hz":qpc_hz,"device_xruns":null,"underruns":null});
            Ok((
                Self {
                    pattern,
                    client,
                    render,
                    clock,
                    event,
                    capacity,
                    frames,
                    qpc_hz,
                    clock_hz,
                },
                info,
            ))
        }
    }

    fn tick(
        &self,
        legs: &mut Endpoints,
        block: u32,
        submitted: u64,
        epoch: Option<u64>,
    ) -> Result<Row, &'static str> {
        // SAFETY: one render worker, same COM apartment. All service calls
        // are bounded to a single negotiated period. No wait inside buffer
        // ownership. The only wait here is *before* the callback begins.
        unsafe {
            if WaitForSingleObject(self.event.0, 1_000) != WAIT_OBJECT_0 {
                return Err("WASAPI render event unavailable");
            }
            let start = qpc()?;
            let mut position = 0;
            let mut hns = 0;
            // The convenience wrapper collapses S_FALSE (inaccurate)
            // into Ok; do not count it as a device clock observation.
            let hr = (self.clock.vtable().GetPosition)(
                self.clock.as_raw(),
                &raw mut position,
                &raw mut hns,
            );
            if hr.0 != 0 || hns == 0 {
                return Err("device clock unavailable or inaccurate");
            }
            let position_qpc = stamp(hns, self.qpc_hz).ok_or("device stamp overflow")?;
            let padding = self
                .client
                .GetCurrentPadding()
                .map_err(|_| "padding unavailable")?;
            if self
                .capacity
                .checked_sub(padding)
                .is_none_or(|free| free < self.frames)
            {
                return Err("event did not expose a full engine period");
            }
            let deadline = deadline(
                epoch.unwrap_or(position),
                submitted + u64::from(self.frames),
                position,
                position_qpc,
                self.clock_hz,
                self.qpc_hz,
            )
            .ok_or("deadline overflow")?;
            let ptr = self
                .render
                .GetBuffer(self.frames)
                .map_err(|_| "render buffer unavailable")?;
            // The negotiated period is at most 512 stereo f32 frames.
            // Keep the mix local, without relying on endpoint alignment.
            if ptr.is_null() {
                let _ = self.render.ReleaseBuffer(0, 0);
                return Err("invalid audio buffer");
            }
            let mut mix = [0.0_f32; 1024];
            let dst = &mut mix[..self.frames as usize * 2];
            let first = render_leg(
                &mut legs.0,
                self.pattern.alternate(),
                block,
                self.pattern.offset,
                dst,
            );
            let second = legs
                .1
                .as_mut()
                .map_or(Ok(Status::Missing), |b| render_leg(b, true, block, 0, dst));
            // Never play unverified audio, even if an endpoint fails.
            let flags = if first.is_err() || second.is_err() {
                AUDCLNT_BUFFERFLAGS_SILENT.0.unsigned_abs()
            } else {
                // SAFETY: GetBuffer granted exactly n frames of stereo
                // f32 storage, disjoint from this local scratch buffer.
                ptr.copy_from_nonoverlapping(dst.as_ptr().cast::<u8>(), size_of_val(dst));
                0
            };
            self.render
                .ReleaseBuffer(self.frames, flags)
                .map_err(|_| "WASAPI submit error")?;
            let end = qpc()?;
            Ok(Row {
                start,
                end,
                deadline,
                submitted,
                position,
                position_qpc,
                padding,
                frames: self.frames,
                legs: [first?, second?],
            })
        }
    }

    fn run(
        &self,
        legs: &mut Endpoints,
        rows: &mut [Row],
        window: &Window,
        ready: &AtomicU64,
        cancel: &AtomicBool,
        used: &mut usize,
    ) -> Result<(), &'static str> {
        for block in 0..WARMUP {
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled");
            }
            self.tick(legs, block, 0, None)?;
        }
        let mut epoch = None;
        let mut first = None;
        let mut submitted = 0;
        for (seq, row) in rows.iter_mut().enumerate() {
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled");
            }
            let block = WARMUP + u32::try_from(seq).map_err(|_| "too many callbacks")?;
            *row = self.tick(legs, block, submitted, epoch)?;
            if seq == 0 {
                ready.store(row.start, Ordering::Release);
            }
            *used += 1;
            epoch.get_or_insert(row.position);
            submitted += u64::from(self.frames);
            if row.legs.iter().any(|s| matches!(s, Status::Mismatch)) {
                return Err("stale, silent or cross-routed L1 signal");
            }
            if window.covered(submitted, *first.get_or_insert(row.start), row.end) {
                return Ok(());
            }
        }
        Err("WASAPI QPC coverage exhausted bounded callback tail")
    }
}

fn qpc() -> Result<u64, &'static str> {
    let mut now = 0;
    // SAFETY: stack output for QueryPerformanceCounter.
    unsafe { QueryPerformanceCounter(&raw mut now) }.map_err(|_| "QPC unavailable")?;
    u64::try_from(now).map_err(|_| "negative QPC")
}

fn collect(
    legs: &mut Endpoints,
    span: Span,
    ready: &AtomicU64,
    cancel: &AtomicBool,
    pattern: Pattern,
) -> Result<Trace, String> {
    // SAFETY: private COM MTA, interfaces not sent across threads.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let _apartment = Apartment;
    let (stream, mut info) = Session::open(pattern)?;
    let window = match span {
        Span::Comparison(seconds) => Window::new(seconds, stream.frames, stream.qpc_hz)?,
        Span::PopupInput => Window::for_popup_input(stream.frames, stream.qpc_hz)?,
    };
    info["coverage"] = json!("frames+qpc-v1");
    let mut rows = vec![Row::default(); window.capacity];
    let mut used = 0;
    // SAFETY: prime the endpoint with silence then start exactly once.
    unsafe {
        stream
            .render
            .GetBuffer(stream.capacity)
            .map_err(|e| e.to_string())?;
        stream
            .render
            .ReleaseBuffer(stream.capacity, AUDCLNT_BUFFERFLAGS_SILENT.0.unsigned_abs())
            .map_err(|e| e.to_string())?;
    }
    let mut index = 0;
    // SAFETY: one registration on this worker, paired with revert on drop.
    let task = AudioTask(
        unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &raw mut index) }
            .map_err(|e| e.to_string())?,
    );
    // SAFETY: session is primed, event assigned, COM thread owns all handles.
    unsafe { stream.client.Start() }.map_err(|e| e.to_string())?;
    let outcome = stream.run(legs, &mut rows, &window, ready, cancel, &mut used);
    // SAFETY: stop on the owning worker on both normal and interrupted runs.
    let stopped = unsafe { stream.client.Stop() };
    drop(task);
    rows.truncate(used);
    let problem = if stopped.is_err() {
        Some("WASAPI stop failed")
    } else {
        outcome.err()
    };
    if used == 0 && problem.is_some() {
        return Err(problem.unwrap_or("stopped").into());
    }
    Ok(Trace {
        pattern,
        rows,
        info,
        problem,
    })
}

// Deliberately starve *only our own* throwaway stream with a bounded
// computation on its normal-priority thread. No priority manipulation,
// machine-wide burner or intentional miss on the measured MMCSS path.
// Actual glitch detection remains the independent trace's responsibility.
fn detector_control(limit: Instant) -> Result<Value, String> {
    // SAFETY: this private worker owns its COM interfaces throughout.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let _apartment = Apartment;
    let (stream, mut info) = Session::open(Pattern::default())?;
    if Instant::now() >= limit {
        return Err("detector control setup timed out".into());
    }
    let n = stream.frames as usize;
    let mut probe = [0.0_f32; 1024];
    for (i, pair) in probe[..2 * n].as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let v = sample(token(false, 0), n, i);
        *pair = [v, -v];
    }
    let service = |duration| -> Result<(), String> {
        let until = Instant::now() + duration;
        let mut sent = false;
        while Instant::now() < until {
            if Instant::now() >= limit {
                return Err("detector control expired".into());
            }
            // SAFETY: one block copied from the local stereo probe, on
            // the owning COM thread. Never write past available frames.
            unsafe {
                if WaitForSingleObject(stream.event.0, 500) != WAIT_OBJECT_0 {
                    return Err("detector control event unavailable".into());
                }
                let pad = stream
                    .client
                    .GetCurrentPadding()
                    .map_err(|e| e.to_string())?;
                if stream.capacity.saturating_sub(pad) < stream.frames {
                    continue;
                }
                let ptr = stream
                    .render
                    .GetBuffer(stream.frames)
                    .map_err(|e| e.to_string())?;
                if ptr.is_null() {
                    let _ = stream.render.ReleaseBuffer(0, 0);
                    return Err("invalid control buffer".into());
                }
                ptr.copy_from_nonoverlapping(probe.as_ptr().cast::<u8>(), n * 8);
                stream
                    .render
                    .ReleaseBuffer(stream.frames, 0)
                    .map_err(|e| e.to_string())?;
                sent = true;
            }
        }
        if sent {
            Ok(())
        } else {
            Err("no detector control packets".into())
        }
    };
    // SAFETY: prime the stream before Start on this same service thread.
    unsafe {
        stream
            .render
            .GetBuffer(stream.capacity)
            .map_err(|e| e.to_string())?;
        stream
            .render
            .ReleaseBuffer(stream.capacity, AUDCLNT_BUFFERFLAGS_SILENT.0.unsigned_abs())
            .map_err(|e| e.to_string())?;
        stream.client.Start().map_err(|e| e.to_string())?;
    }
    let result = (|| {
        info["kind"] = json!("wasapi-private-cpu");
        info["start_qpc"] = json!(qpc()?);
        service(Duration::from_millis(250))?;
        info["load_start_qpc"] = json!(qpc()?);
        let until = (Instant::now() + Duration::from_millis(150)).min(limit);
        let mut x = 1_u64;
        while Instant::now() < until {
            for _ in 0..1024 {
                x = std::hint::black_box(x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
            }
        }
        info["load_end_qpc"] = json!(qpc()?);
        service(Duration::from_millis(500))?;
        info["end_qpc"] = json!(qpc()?);
        Ok::<_, String>(info)
    })();
    // SAFETY: Stop paired with successful Start, also upon observer error.
    unsafe { stream.client.Stop() }.map_err(|e| e.to_string())?;
    result
}
