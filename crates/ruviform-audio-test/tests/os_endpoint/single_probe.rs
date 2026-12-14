//! Capture-relative one-shot measurement, not an ADC/DAC latency estimate.
use super::{
    Arc, AtomicBool, AudioFormat, BufferSize, CaseResult, DeviceError, Direction, Duration,
    EndpointCandidate, InputStream, InputStreamConfig, Ordering, OutputStream, OutputStreamConfig,
    Pair, default_host, emit_record, endpoint_record_at, enumerate_devices, thread,
};
use ruviform_audio_test::oracle::loopback::locate_probe;
use std::sync::atomic::{AtomicU32, AtomicUsize};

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

struct Probe {
    samples: Vec<AtomicU32>,
    captured: AtomicUsize,
    rendered: AtomicUsize,
    error: AtomicBool,
}
impl Probe {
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
    let send = lag / 16;
    let size = lag + CODE.len();
    let state = Arc::new(Probe {
        samples: (0..size).map(|_| AtomicU32::new(0)).collect(),
        captured: AtomicUsize::new(0),
        rendered: AtomicUsize::new(0),
        error: AtomicBool::new(false),
    });
    let Some((rx, tx)) = open_pair(&capture, &render, input, output, &state, send) else {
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
    let header = format!(
        "rate={rate} captured={n} sent_index={send} rendered={rendered} domains={domains:?} origin=capture[0] common_epoch=unproven latency=None"
    );
    if stopped.0.is_err()
        || stopped.1.is_err()
        || state.error.load(Ordering::Acquire)
        || rendered < send + CODE.len()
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
    send: usize,
) -> Option<Streams> {
    let rx = state.clone();
    let mut cursor = 0;
    let input_stream = capture.device.open_input_stream(
        &InputStreamConfig {
            format: input,
            buffer_size: BufferSize::Default,
        },
        Box::new(move |data, _| {
            if let Some(lane) = data.channel(0) {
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
    let mut position = 0usize;
    let output_stream = render.device.open_output_stream(
        &OutputStreamConfig {
            format: output,
            buffer_size: BufferSize::Default,
        },
        Box::new(move |mut data, _| {
            data.data_mut().fill(0.);
            if let Some(lane) = data.channel_mut(0) {
                for v in lane {
                    if let Some(&x) = position.checked_sub(send).and_then(|i| CODE.get(i)) {
                        *v = 0.125 * x;
                    }
                    position = position.saturating_add(1);
                }
                tx.rendered.store(position, Ordering::Release);
            } else {
                tx.error.store(true, Ordering::Release);
            }
        }),
        state.on_error(),
    );

    Some((input_stream.ok()?, output_stream.ok()?))
}
