//! `cargo run --locked --quiet -p ruviform-cli-sample --example spectrum_recipe`
//! `cargo test --locked -p ruviform-cli-sample --example spectrum_recipe`
//!
//! Non-RT, mono 48 kHz. No padding, resampling, normalization or implicit
//! f32 conversion. One independent rectangular window per job, one shared
//! f64 plan and private scratch per worker. A bounded queue does not bound
//! the retained input/output vectors: this example admits 1–3 windows.
//! Do not parallelize stateful, history-dependent stages this way.
//! The separate f32 display path returns raw one-sided magnitudes only.
use ruviform_audio_analysis::SpectrumAnalyzer;
use ruviform_exec::{CancellationToken, OfflineConfig, OfflineDriver, OfflineError, Progress};
use ruviform_numeric::{
    Error as NumericError,
    stft::{StftPlan, StftWorkspace},
    window::Window,
};
use ruviform_rt::{Processor, RtContext, RtProcessor};
use std::{convert::Infallible, fmt, sync::Arc};

#[derive(Debug)]
enum RecipeError {
    Length,
    NonFinite,
    Order,
    Oracle,
    Driver(OfflineError),
    Plan(NumericError),
    Frame(usize, NumericError),
    Display(ruviform_media_core::Error),
}
impl fmt::Display for RecipeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Driver(e) => write!(f, "driver: {e}"),
            Self::Plan(e) => write!(f, "f64 plan: {e}"),
            Self::Frame(i, e) => write!(f, "frame {i}: {e}"),
            Self::Display(e) => write!(f, "f32 display: {e}"),
            other => write!(f, "{other:?}"),
        }
    }
}
#[derive(Clone, Copy)]
enum Mode {
    Sequential,
    Parallel,
}
#[derive(Clone)]
struct FrameIo {
    seq: usize,
    input: [f64; 4],
    re: [f64; 4],
    im: [f64; 4],
    error: Option<NumericError>,
}
#[derive(Clone)]
struct Stage;
struct Worker {
    plan: Arc<StftPlan>,
    ws: StftWorkspace,
}
impl Processor for Stage {
    type Setup = Arc<StftPlan>;
    type Rt = Worker;
    type Error = Infallible;
    fn prepare(&mut self, plan: Self::Setup) -> Result<Worker, Infallible> {
        let ws = StftWorkspace::new(&plan);
        Ok(Worker { plan, ws })
    }
}
impl RtProcessor for Worker {
    type Io = FrameIo;
    fn process(&mut self, io: &mut FrameIo, _: &RtContext) {
        // The input is already sliced. Frame zero, never io.seq.
        io.error = self
            .plan
            .frame_into(&mut self.ws, &io.input, 0, &mut io.re, &mut io.im)
            .err();
    }
}
fn validate_output(results: &[FrameIo], expected: usize) -> Result<(), RecipeError> {
    if results.len() != expected {
        return Err(RecipeError::Order);
    }
    for (i, item) in results.iter().enumerate() {
        if item.seq != i {
            return Err(RecipeError::Order);
        }
        if let Some(e) = item.error {
            return Err(RecipeError::Frame(i, e));
        }
        if item.re.iter().chain(&item.im).any(|v| !v.is_finite()) {
            return Err(RecipeError::NonFinite);
        }
    }
    Ok(())
}
fn analyze_f64(
    signal: &[f64],
    mode: Mode,
    cancel: &CancellationToken,
    progress: &Progress,
) -> Result<Vec<FrameIo>, RecipeError> {
    if !matches!(signal.len(), 4 | 8 | 12) {
        return Err(RecipeError::Length);
    }
    if signal.iter().any(|v| !v.is_finite()) {
        return Err(RecipeError::NonFinite);
    }
    let plan =
        Arc::new(StftPlan::new(4, 4, Window::Rectangular, 48_000).map_err(RecipeError::Plan)?);
    let jobs = signal
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .map(|(seq, &input)| FrameIo {
            seq,
            input,
            re: [0.; 4],
            im: [0.; 4],
            error: None,
        })
        .collect();
    let mut stage = Stage;
    let results = match mode {
        Mode::Sequential => OfflineDriver::run(&mut stage, plan, jobs, cancel, progress),
        Mode::Parallel => OfflineDriver::run_parallel(
            OfflineConfig {
                workers: 2,
                queue_capacity: 1,
            },
            &stage,
            plan,
            jobs,
            cancel,
            progress,
        ),
    }
    .map_err(RecipeError::Driver)?;
    validate_output(&results, signal.len() / 4)?;
    Ok(results)
}
fn analyze_f32(samples: &[f32]) -> Result<[f32; 3], RecipeError> {
    if samples.len() != 4 {
        return Err(RecipeError::Length);
    }
    if samples.iter().any(|x| !x.is_finite()) {
        return Err(RecipeError::NonFinite);
    }
    let mut display = SpectrumAnalyzer::new(4, ruviform_dsp::Window::Rectangular)
        .map_err(RecipeError::Display)?;
    display.process(samples);
    let bins: [f32; 3] = display
        .magnitudes()
        .try_into()
        .map_err(|_| RecipeError::Length)?;
    if bins.iter().any(|x| !x.is_finite()) {
        return Err(RecipeError::NonFinite);
    }
    Ok(bins)
}
fn check_frame(item: &FrameIo, re: [f64; 4], im: [f64; 4]) -> Result<(), RecipeError> {
    if item
        .re
        .iter()
        .chain(&item.im)
        .zip(re.into_iter().chain(im))
        .all(|(&v, w)| v.is_finite() && (v - w).abs() <= 1e-9)
    {
        Ok(())
    } else {
        Err(RecipeError::Oracle)
    }
}

const MONO: [f64; 12] = [1., 0., 0., 0., 1., -1., 1., -1., 16_777_217., 0., 0., 0.];
fn run_demo() -> Result<String, RecipeError> {
    let run = |mode| {
        let progress = Progress::new();
        let out = analyze_f64(&MONO, mode, &CancellationToken::new(), &progress)?;
        if (progress.completed(), progress.total()) != (3, 3) {
            return Err(RecipeError::Order);
        }
        for (item, re) in out
            .iter()
            .zip([[1.; 4], [0., 0., 4., 0.], [16_777_217.; 4]])
        {
            check_frame(item, re, [0.; 4])?;
        }
        Ok(out)
    };
    let sequential = run(Mode::Sequential)?;
    let parallel = run(Mode::Parallel)?;
    for (a, b) in sequential.iter().zip(&parallel) {
        if a.re.map(f64::to_bits) != b.re.map(f64::to_bits)
            || a.im.map(f64::to_bits) != b.im.map(f64::to_bits)
        {
            return Err(RecipeError::Oracle);
        }
    }
    let display = analyze_f32(&[1., -1., 1., -1.])?;
    if display
        .iter()
        .zip([0., 0., 4.])
        .any(|(x, y)| (x - y).abs() > 1e-6)
    {
        return Err(RecipeError::Oracle);
    }
    Ok(format!(
        "f64 frames={} bins={} dc_last={:.0} parallel=match f32 bins={} nyquist={:.0}",
        sequential.len(),
        sequential[0].re.len(),
        sequential[2].re[0],
        display.len(),
        display[2]
    ))
}
fn main() -> std::process::ExitCode {
    match run_demo() {
        Ok(line) => {
            println!("{line}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(x: &[f64], mode: Mode) -> Result<Vec<FrameIo>, RecipeError> {
        analyze_f64(x, mode, &CancellationToken::new(), &Progress::new())
    }

    #[test]
    fn demo_and_short_inputs() {
        assert_eq!(
            run_demo().unwrap(),
            "f64 frames=3 bins=4 dc_last=16777217 parallel=match f32 bins=3 nyquist=4"
        );
        for mode in [Mode::Sequential, Mode::Parallel] {
            for n in [4, 8, 12] {
                assert_eq!(run(&MONO[..n], mode).unwrap().len(), n / 4);
            }
            for n in [0, 3, 5, 16] {
                assert!(matches!(
                    run(&[f64::NAN; 16][..n], mode),
                    Err(RecipeError::Length)
                ));
                assert!(matches!(
                    analyze_f32(&[f32::NAN; 16][..n]),
                    Err(RecipeError::Length)
                ));
            }
            for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                assert!(matches!(run(&[v; 4], mode), Err(RecipeError::NonFinite)));
            }
        }
        for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            assert!(matches!(analyze_f32(&[v; 4]), Err(RecipeError::NonFinite)));
        }
    }

    #[test]
    fn recipe_preserves_phase() {
        let re = [1., 0., -1., 0.];
        let im = [0., -1., 0., 1.];
        for mode in [Mode::Sequential, Mode::Parallel] {
            let mut out = run(&[0., 1., 0., 0.], mode).unwrap();
            check_frame(&out[0], re, im).unwrap();
            out[0].im[1] = 1.;
            assert!(matches!(
                check_frame(&out[0], re, im),
                Err(RecipeError::Oracle)
            ));
        }
        let display = analyze_f32(&[0., 1., 0., 0.]).unwrap();
        assert!(display.iter().all(|v| (v - 1.).abs() <= 1e-6));
    }

    #[test]
    fn no_partial_results_on_cancellation() {
        for mode in [Mode::Sequential, Mode::Parallel] {
            let token = CancellationToken::new();
            token.cancel();
            let progress = Progress::new();
            assert!(matches!(
                analyze_f64(&MONO, mode, &token, &progress),
                Err(RecipeError::Driver(OfflineError::Cancelled))
            ));
            assert_eq!(progress.completed(), 0);
        }
    }

    #[test]
    fn rejects_each_corrupted_output_separately() {
        let good = run(&MONO, Mode::Sequential).unwrap();
        assert!(matches!(validate_output(&good, 2), Err(RecipeError::Order)));
        let mut bad = good.clone();
        bad.swap(0, 1);
        assert!(matches!(validate_output(&bad, 3), Err(RecipeError::Order)));
        let mut bad = good.clone();
        bad[1].error = Some(NumericError::InvalidValue("frame"));
        assert!(matches!(
            validate_output(&bad, 3),
            Err(RecipeError::Frame(1, NumericError::InvalidValue("frame")))
        ));
        let mut bad = good.clone();
        bad[0].re[0] = f64::NAN;
        assert!(matches!(
            validate_output(&bad, 3),
            Err(RecipeError::NonFinite)
        ));
        let mut bad = good;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "simulate accidental conversion to display precision"
        )]
        let reduced = bad[2].re[0] as f32;
        bad[2].re[0] = f64::from(reduced);
        assert!(matches!(
            check_frame(&bad[2], [16_777_217.; 4], [0.; 4]),
            Err(RecipeError::Oracle)
        ));
    }
}
