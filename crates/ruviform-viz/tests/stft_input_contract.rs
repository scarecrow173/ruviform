//! Public STFT producer / immutable PCM source boundary.
use std::sync::Mutex;

use ruviform_exec::CancellationToken;
use ruviform_numeric::window::Window;
use ruviform_viz::{
    PcmBlock, Result, SpectrumData, Stft, StftConfig, VizError, WaveformInfo, WaveformSource,
};

#[derive(Default)]
struct Source {
    frames: u64,
    budget: Option<usize>,
    fault: Option<Fault>,
    reads: Mutex<Vec<(u64, usize)>>,
    cancel: Option<CancellationToken>,
}

#[derive(Copy, Clone)]
enum Fault {
    Short,
    Shifted,
    Extra,
    Layout,
    NaN,
    Backend,
}

impl WaveformSource for Source {
    fn info(&self) -> WaveformInfo {
        WaveformInfo {
            sample_rate: 48_000,
            channels: 2,
            frames: self.frames,
        }
    }

    fn read(&self, start: u64, wanted: usize) -> Result<PcmBlock> {
        self.reads.lock().unwrap().push((start, wanted));
        if self.budget.is_some_and(|limit| wanted > limit) {
            return Err(VizError::Source("per-read PCM limit exceeded".into()));
        }
        let frames = wanted.min(usize::try_from(self.frames.saturating_sub(start)).unwrap());
        let mut block = PcmBlock {
            start,
            frames,
            samples: (0..frames)
                .flat_map(|offset| {
                    let value = f64::from(
                        u32::try_from(start).unwrap() + u32::try_from(offset).unwrap() + 1,
                    );
                    [value, -value]
                })
                .collect(),
        };
        match self.fault {
            Some(Fault::Short) => {
                block.frames -= 1;
                block.samples.truncate(block.frames * 2);
            }
            Some(Fault::Shifted) => block.start += 1,
            Some(Fault::Extra) => {
                block.frames += 1;
                block.samples.extend([0.0, 0.0]);
            }
            Some(Fault::Layout) => {
                block.samples.pop();
            }
            Some(Fault::NaN) if start == 0 => block.samples[0] = f64::NAN,
            Some(Fault::Backend) => return Err(VizError::Source("backend failure".into())),
            _ => {}
        }
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        Ok(block)
    }
}

fn config(read_chunk: u64) -> StftConfig {
    StftConfig {
        fft_size: 8,
        hop: 3,
        window: Window::Rectangular,
        center: true,
        read_chunk,
    }
}

#[test]
fn stft_reads_only_in_range_chunks_and_preserves_edge_padding() {
    let src = Source {
        frames: 7,
        budget: Some(2),
        ..Source::default()
    };
    let result = Stft::analyze(&src, 0, &config(2), None, None).unwrap();
    assert_eq!(result.info().frames, 4);
    let dc = result.source().read_tile(0..4, 0..1).unwrap();
    let SpectrumData::Complex { re, im } = dc.data else {
        panic!("expected complex FFT")
    };
    assert_eq!(re, [10.0, 28.0, 25.0, 13.0]);
    assert_eq!(im, [0.0; 4]);
    assert_eq!(
        *src.reads.lock().unwrap(),
        [
            (0, 2),
            (2, 2),
            (0, 2),
            (2, 2),
            (4, 2),
            (6, 1),
            (2, 2),
            (4, 2),
            (6, 1),
            (5, 2),
        ]
    );
    let reference = Source {
        frames: 7,
        ..Source::default()
    };
    let unchunked = Stft::analyze(&reference, 0, &config(64), None, None).unwrap();
    let bounded = result.source().read_tile(0..4, 0..5).unwrap();
    let whole = unchunked.source().read_tile(0..4, 0..5).unwrap();
    assert_eq!(bounded.data, whole.data);
}

#[test]
fn malformed_in_range_reads_are_not_synthetic_silence() {
    for fault in [Fault::Short, Fault::Shifted, Fault::Extra, Fault::Layout] {
        let src = Source {
            frames: 7,
            fault: Some(fault),
            ..Source::default()
        };
        assert!(matches!(
            Stft::analyze(&src, 0, &config(2), None, None),
            Err(VizError::Source(_))
        ));
    }
}

#[test]
fn cancel_and_backend_errors_stop_before_more_reads() {
    let cancel = CancellationToken::new();
    let src = Source {
        frames: 7,
        cancel: Some(cancel.clone()),
        ..Source::default()
    };
    assert!(matches!(
        Stft::analyze(&src, 0, &config(2), Some(&cancel), None),
        Err(VizError::Cancelled)
    ));
    assert_eq!(*src.reads.lock().unwrap(), [(0, 2)]);
    let src = Source {
        frames: 7,
        fault: Some(Fault::Backend),
        ..Source::default()
    };
    assert!(matches!(
        Stft::analyze(&src, 0, &config(2), None, None),
        Err(VizError::Source(message)) if message == "backend failure"
    ));
    assert_eq!(src.reads.lock().unwrap().len(), 1);
}

#[test]
fn non_finite_in_range_data_remains_an_explicit_gap() {
    let source = Source {
        frames: 7,
        fault: Some(Fault::NaN),
        ..Source::default()
    };
    let result = Stft::analyze(&source, 0, &config(2), None, None).unwrap();
    let data = result
        .source()
        .read_tile(0..4, 0..5)
        .unwrap()
        .data
        .magnitudes();
    assert!(data[..10].iter().all(|v| v.is_nan()));
    assert!(data[10..].iter().all(|v| v.is_finite()));
}

#[test]
fn oversized_plan_rejected_before_io() {
    let src = Source {
        frames: u64::MAX,
        ..Source::default()
    };
    assert!(matches!(
        Stft::analyze(
            &src,
            0,
            &StftConfig {
                hop: 1,
                ..config(1)
            },
            None,
            None
        ),
        Err(VizError::Invalid(_))
    ));
    assert!(src.reads.lock().unwrap().is_empty());
}
