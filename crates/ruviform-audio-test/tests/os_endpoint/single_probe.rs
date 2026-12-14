//! Capture-relative one-shot measurement, not an ADC/DAC latency estimate.
use super::{
    Arc, AtomicBool, AudioFormat, BufferSize, CaseResult, DeviceError, Direction, Duration,
    EndpointCandidate, InputStream, InputStreamConfig, Ordering, OutputStream, OutputStreamConfig,
    Pair, default_host, emit_record, endpoint_record_at, enumerate_devices, thread,
};
use ruviform_audio_test::oracle::loopback::locate_probe;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize};

const CODE: [f32; 13] = [1., 1., 1., 1., 1., -1., -1., 1., 1., -1., 1., -1., 1.];
const ID: &str = "rf1381.audio.virtual-endpoint.single-probe";

fn selected(candidates: Vec<EndpointCandidate>, name: &str) -> Option<EndpointCandidate> {
    let mut matches = candidates.into_iter().filter(|c| c.name == name);
    let chosen = matches.next()?;
    (chosen.stem.is_some() && matches.next().is_none()).then_some(chosen)
}

fn explicit_pair() -> Option<Pair> {
    let render = std::env::var("RUVIFORM_PROBE_RENDER_NAME").ok()?;
    let capture = std::env::var("RUVIFORM_PROBE_CAPTURE_NAME").ok()?;
    let host = default_host().ok()?;
    let render = selected(enumerate_devices(&host, Direction::Render).ok()?, &render)?;
    let capture = selected(enumerate_devices(&host, Direction::Capture).ok()?, &capture)?;
    (render.stem == capture.stem).then_some(Pair { render, capture })
}

// Opening or starting capture is not proof that it delivered a frame.
// Render silence until the first nonempty capture block was published.
// This also permits loopbacks that start delivering only *after* render.
#[derive(Default)]
struct Emission {
    position: usize,
    start: Option<usize>,
}
impl Emission {
    fn render(&mut self, lane: &mut [f32], armed: bool, delay: usize) {
        lane.fill(0.);
        if self.start.is_none() && armed && !lane.is_empty() {
            self.start = self.position.checked_add(delay);
        }
        if let Some(start) = self.start {
            for (i, sample) in lane.iter_mut().enumerate() {
                if let Some(&x) = self
                    .position
                    .saturating_add(i)
                    .checked_sub(start)
                    .and_then(|n| CODE.get(n))
                {
                    *sample = 0.125 * x;
                }
            }
        }
        self.position = self.position.saturating_add(lane.len());
    }
}

// Validate carried capture positions only. A missing position is not an
// inferred zero, nor can continuity on one side prove a shared clock.
#[derive(Default)]
struct CaptureAxis {
    next: Option<u64>,
    missing: bool,
}
impl CaptureAxis {
    fn observe(&mut self, position: Option<u64>, frames: usize) -> bool {
        let Some(position) = position else {
            self.missing = true;
            self.next = None;
            return true;
        };
        if self.next.is_some_and(|expected| expected != position) {
            return false;
        }
        self.next = u64::try_from(frames)
            .ok()
            .and_then(|n| position.checked_add(n));
        self.next.is_some()
    }
}

struct Probe {
    samples: Vec<AtomicU32>,
    captured: AtomicUsize,
    rendered: AtomicUsize,
    send_at: AtomicUsize,
    capture_domain: AtomicU64,
    missing_position: AtomicBool,
    position_break: AtomicBool,
    error: AtomicBool,
}
impl Probe {
    fn new(size: usize) -> Self {
        Self {
            samples: (0..size).map(|_| AtomicU32::new(0)).collect(),
            captured: AtomicUsize::new(0),
            rendered: AtomicUsize::new(0),
            send_at: AtomicUsize::new(usize::MAX),
            capture_domain: AtomicU64::new(0),
            missing_position: AtomicBool::new(false),
            position_break: AtomicBool::new(false),
            error: AtomicBool::new(false),
        }
    }

    fn on_error(self: &Arc<Self>) -> Box<dyn FnMut(DeviceError) + Send> {
        let state = self.clone();
        Box::new(move |_| state.error.store(true, Ordering::Release))
    }
}

pub(super) fn run() {
    let record = |result: CaseResult, rate: u32, details: String| {
        emit_record(
            &endpoint_record_at(ID, "single-probe-v1", rate).with_result(result, details.clone()),
        );
        assert_ne!(result, CaseResult::Fail, "{details}");
    };
    let Some(Pair { capture, render }) = explicit_pair() else {
        return record(
            CaseResult::NotRun,
            48_000,
            "explicit unique virtual pair not provisioned".into(),
        );
    };
    let (Some(input), Some(output)) = (capture.format, render.format) else {
        return record(CaseResult::NotRun, 48_000, "no f32 format".into());
    };
    let rate = input.sample_rate.get();
    if input.sample_rate != output.sample_rate || rate > 131_072 {
        return record(
            CaseResult::Unsupported,
            rate,
            "rate mismatch or probe search bound exceeded".into(),
        );
    }
    let lag = usize::try_from(rate).unwrap() * 2;
    let delay = lag / 16;
    let size = lag + CODE.len();
    let state = Arc::new(Probe::new(size));
    let Some((rx, tx)) = open_pair(&capture, &render, input, output, &state, delay) else {
        return record(
            CaseResult::NotRun,
            rate,
            "selected pair could not open".into(),
        );
    };
    if rx.format().sample_rate != input.sample_rate || tx.format().sample_rate != input.sample_rate
    {
        return record(CaseResult::Unsupported, rate, "opened rates changed".into());
    }
    let domains = (rx.clock_domain(), tx.clock_domain());
    state
        .capture_domain
        .store(domains.0.get(), Ordering::Release);
    if rx.start().is_err() {
        return record(CaseResult::Fail, rate, "capture start failed".into());
    }
    if tx.start().is_err() {
        let _ = rx.stop();
        return record(CaseResult::Fail, rate, "render start failed".into());
    }
    thread::sleep(Duration::from_secs(3));
    let stopped = (tx.stop(), rx.stop());
    drop((tx, rx));
    let n = state.captured.load(Ordering::Acquire);
    let rendered = state.rendered.load(Ordering::Acquire);
    let start = state.send_at.load(Ordering::Acquire);
    let sent = (start != usize::MAX
        && start
            .checked_add(CODE.len())
            .is_some_and(|end| end <= rendered))
    .then_some(start);
    let broken = state.position_break.load(Ordering::Acquire);
    let missing = state.missing_position.load(Ordering::Acquire);
    let header = format!(
        "rate={rate} captured={n} sent_index={sent:?} capture_position_missing={missing} domain_or_position_break={broken} rendered={rendered} domains={domains:?} origin=capture[0] common_epoch=unproven latency=None"
    );
    if stopped.0.is_err()
        || stopped.1.is_err()
        || state.error.load(Ordering::Acquire)
        || broken
        || sent.is_none()
        || n != size
    {
        return record(
            CaseResult::Fail,
            rate,
            format!("{header} stream_error_or_short_capture"),
        );
    }
    let samples: Vec<_> = state
        .samples
        .iter()
        .map(|v| f32::from_bits(v.load(Ordering::Relaxed)))
        .collect();
    match locate_probe(&CODE, &samples, lag) {
        Ok(m) => record(
            CaseResult::Pass,
            rate,
            format!(
                "{header} detection=pass start={} signed_score={} polarity={} runner_up_abs={}",
                m.start_frame,
                m.signed_score,
                m.signed_score.signum(),
                m.runner_up_abs
            ),
        ),
        Err(e) => record(CaseResult::Fail, rate, format!("{header} detection={e:?}")),
    }
}

type Streams = (Box<dyn InputStream>, Box<dyn OutputStream>);
fn open_pair(
    capture: &EndpointCandidate,
    render: &EndpointCandidate,
    input: AudioFormat,
    output: AudioFormat,
    state: &Arc<Probe>,
    delay: usize,
) -> Option<Streams> {
    let rx = state.clone();
    let mut cursor = 0;
    let mut axis = CaptureAxis::default();
    let input_stream = capture.device.open_input_stream(
        &InputStreamConfig {
            format: input,
            buffer_size: BufferSize::Default,
        },
        Box::new(move |data, info| {
            if let Some(lane) = data.channel(0) {
                if cursor == rx.samples.len() || lane.is_empty() {
                    return;
                }
                if info.clock_domain.get() != rx.capture_domain.load(Ordering::Acquire)
                    || !axis.observe(info.frame_position, lane.len())
                {
                    rx.position_break.store(true, Ordering::Release);
                }
                if axis.missing {
                    rx.missing_position.store(true, Ordering::Release);
                }
                for (slot, &v) in rx.samples[cursor..].iter().zip(lane) {
                    slot.store(v.to_bits(), Ordering::Relaxed);
                    cursor += 1;
                }
                rx.captured.store(cursor, Ordering::Release);
            } else {
                rx.error.store(true, Ordering::Release);
            }
        }),
        state.on_error(),
    );
    let tx = state.clone();
    let mut emission = Emission::default();
    let output_stream = render.device.open_output_stream(
        &OutputStreamConfig {
            format: output,
            buffer_size: BufferSize::Default,
        },
        Box::new(move |mut data, _| {
            data.data_mut().fill(0.);
            if let Some(lane) = data.channel_mut(0) {
                let armed = tx.captured.load(Ordering::Acquire) != 0
                    && !tx.position_break.load(Ordering::Acquire)
                    && !tx.error.load(Ordering::Acquire);
                emission.render(lane, armed, delay);
                if let Some(start) = emission.start {
                    tx.send_at.store(start, Ordering::Release);
                }
                tx.rendered.store(emission.position, Ordering::Release);
            } else {
                tx.error.store(true, Ordering::Release);
            }
        }),
        state.on_error(),
    );

    Some((input_stream.ok()?, output_stream.ok()?))
}

#[test]
fn one_shot_waits_for_capture_and_preserves_absolute_index_across_buffer_splits() {
    for armed_at in [0, 1, 23] {
        for chunk in 1..=CODE.len() + 1 {
            let mut samples = [f32::NAN; 80];
            let mut emission = Emission::default();
            emission.render(&mut samples[..armed_at], false, 7);
            assert_eq!(emission.start, None);
            for lane in samples[armed_at..].chunks_mut(chunk) {
                emission.render(lane, true, 7);
            }
            let start = armed_at + 7;
            assert_eq!(emission.start, Some(start));
            let mut expected = [0.0; 80];
            expected[start..start + CODE.len()].copy_from_slice(&CODE.map(|v| v * 0.125));
            assert_eq!(samples.map(f32::to_bits), expected.map(f32::to_bits));
            assert_eq!(
                locate_probe(&CODE, &samples, 67).unwrap().start_frame,
                start
            );
        }
    }
}

#[test]
fn capture_axis_never_invents_an_origin_or_joins_known_gaps() {
    let mut axis = CaptureAxis::default();
    assert!(axis.observe(Some(405), 13));
    assert!(axis.observe(Some(418), 2));
    assert!(!axis.observe(Some(421), 1));
    assert!(!axis.observe(Some(419), 1));
    assert!(axis.observe(None, 3));
    assert!(axis.missing);
    assert!(axis.observe(Some(0), 1));
    assert!(axis.missing);
    assert!(!CaptureAxis::default().observe(Some(u64::MAX), 1));
}
