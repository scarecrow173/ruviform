//! Compare each bounded read plan against the existing single-read reference.
use ruviform_exec::CancellationToken;
use ruviform_viz::{
    Aggregate, BinAxis, FrameGrid, Result, RowSpec, Spectrogram, SpectrumData, SpectrumInfo,
    SpectrumSource, SpectrumTile, TileRequest, VizError,
};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy)]
enum Mode {
    Linear,
    Complex,
    Cancel,
    Fail,
    Short,
    WrongStart,
}
struct Recording {
    frames: u64,
    bins: usize,
    mode: Mode,
    token: CancellationToken,
    sizes: Mutex<Vec<usize>>,
}
impl Recording {
    fn new(frames: u64, bins: usize, mode: Mode) -> Arc<Self> {
        Arc::new(Self {
            frames,
            bins,
            mode,
            token: CancellationToken::new(),
            sizes: Mutex::new(Vec::new()),
        })
    }
    fn request(&self) -> TileRequest {
        TileRequest {
            frames: 0..self.frames,
            rows: RowSpec::uniform(self.bins, 1),
            cols: 1,
            aggregate: Aggregate::Max,
        }
    }
    fn sizes(&self) -> Vec<usize> {
        std::mem::take(&mut *self.sizes.lock().unwrap())
    }
}
impl SpectrumSource for Recording {
    fn info(&self) -> SpectrumInfo {
        SpectrumInfo {
            frames: self.frames,
            bins: self.bins,
            grid: FrameGrid::new(4, 2, 0).unwrap(),
            axis: BinAxis::Uniform {
                first_hz: 0.,
                step_hz: 1.,
            },
            sample_rate: 48000,
        }
    }
    fn read_tile(&self, frames: Range<u64>, bins: Range<usize>) -> Result<SpectrumTile> {
        let nf = usize::try_from(frames.end - frames.start).unwrap();
        let n = nf * bins.len();
        let mut sizes = self.sizes.lock().unwrap();
        sizes.push(n);
        if sizes.len() == 2 {
            if matches!(self.mode, Mode::Cancel) {
                self.token.cancel();
            }
            if matches!(self.mode, Mode::Fail) {
                return Err(VizError::Unavailable("backend"));
            }
        }
        let mut values = Vec::new();
        for f in frames.clone() {
            for b in bins.clone() {
                let small = usize::try_from(f % 10000).unwrap();
                values.push(if matches!(self.mode, Mode::Complex) {
                    [
                        1e17,
                        1.,
                        3.,
                        f64::NAN,
                        f64::INFINITY,
                        2.3,
                        7.,
                        f64::NEG_INFINITY,
                    ][(3 * small + 5 * b) % 8]
                } else {
                    f64::from(u32::try_from(10 * small + b).unwrap())
                });
            }
        }
        let data = match self.mode {
            Mode::Complex => SpectrumData::Complex {
                re: values,
                im: vec![2.; n],
            },
            Mode::Short => SpectrumData::Complex {
                re: values,
                im: vec![0.; n - 1],
            },
            _ => SpectrumData::Magnitude(values),
        };
        Ok(SpectrumTile {
            frame_start: frames.start + u64::from(matches!(self.mode, Mode::WrongStart)),
            frames: nf,
            bin_start: bins.start,
            bins: bins.len(),
            data,
        })
    }
}

#[test]
fn strictly_bounds_each_read_and_folds_globally() {
    let src = Recording::new(1000, 4, Mode::Linear);
    let s = Spectrogram::new(src.clone());
    let mut req = src.request();
    s.tile_bounded(&req, 17, None).unwrap();
    assert_eq!(src.sizes(), vec![16; 250]);
    req.frames = 0..4;
    req.cols = 2;
    req.rows = RowSpec::uniform(4, 2);
    assert_eq!(
        s.tile_bounded(&req, 3, None).unwrap().values,
        [11., 31., 13., 33.]
    );
    req.aggregate = Aggregate::Mean;
    assert_eq!(
        s.tile_bounded(&req, 5, None).unwrap().values,
        [5.5, 25.5, 7.5, 27.5]
    );
    let wide = Recording::new(1, 10, Mode::Linear);
    Spectrogram::new(wide.clone())
        .tile_bounded(&wide.request(), 3, None)
        .unwrap();
    assert_eq!(wide.sizes(), [3, 3, 3, 1]);
}

#[test]
fn compare_bits_for_complex_overlapping_missing_and_upsampled_columns() {
    let src = Recording::new(37, 5, Mode::Complex);
    let s = Spectrogram::new(src.clone());
    for frames in [3..31, 7..9, 0..42] {
        for cols in [1, 2, 5, 17, 37] {
            for aggregate in [Aggregate::Max, Aggregate::Mean] {
                let req = TileRequest {
                    frames: frames.clone(),
                    rows: RowSpec {
                        bins: vec![3..5, 2..2, 0..5, 1..3, 4..12],
                    },
                    cols,
                    aggregate,
                };
                let expected = s.tile(&req).unwrap();
                let total = src.sizes()[0];
                for k in [1, 7, 256] {
                    let out = s.tile_bounded(&req, k, None).unwrap();
                    let reads = src.sizes();
                    assert!(reads.iter().all(|&n| n <= k));
                    assert_eq!(reads.iter().sum::<usize>(), total);
                    assert!(
                        out.columns()
                            .map(|c| c.frames)
                            .eq(expected.columns().map(|c| c.frames))
                    );
                    for (&x, &y) in out.values.iter().zip(&expected.values) {
                        assert!((x.is_nan() && y.is_nan()) || x.to_bits() == y.to_bits());
                    }
                }
            }
        }
    }
}

#[test]
fn cancellation_source_and_shape_failures() {
    for mode in [Mode::Cancel, Mode::Fail, Mode::Short, Mode::WrongStart] {
        let src = Recording::new(5, 2, mode);
        let error = Spectrogram::new(src.clone())
            .tile_bounded(&src.request(), 2, Some(&src.token))
            .unwrap_err();
        match mode {
            Mode::Cancel => assert!(matches!(error, VizError::Cancelled)),
            Mode::Fail => assert!(matches!(error, VizError::Unavailable("backend"))),
            _ => assert!(matches!(error, VizError::Source(_))),
        }
    }
}

#[test]
fn empty_and_maximal_ranges_do_not_overflow() {
    let src = Recording::new(u64::MAX, 2, Mode::Linear);
    let s = Spectrogram::new(src.clone());
    let mut req = src.request();
    req.frames = u64::MAX..u64::MAX;
    req.cols = 5;
    let empty = s.tile_bounded(&req, 1, None).unwrap();
    assert!(
        empty
            .columns()
            .all(|c| c.frames == req.frames && c.count == 0)
    );
    req.frames = u64::MAX - 2..u64::MAX;
    assert!(matches!(
        s.tile_bounded(&req, 0, None),
        Err(VizError::Invalid(_))
    ));
    let cols = req.cols;
    req.cols = usize::MAX;
    assert!(matches!(
        s.tile_bounded(&req, 1, None),
        Err(VizError::Invalid(_))
    ));
    req.rows = RowSpec::uniform(2, 2);
    assert!(matches!(
        s.tile_bounded(&req, 1, None),
        Err(VizError::Invalid(_))
    ));
    assert_eq!(src.sizes(), [] as [usize; 0]);
    req.cols = cols;
    let result = s.tile_bounded(&req, 1, None).unwrap();
    assert_eq!(
        result.columns().last().unwrap().frames,
        u64::MAX - 1..u64::MAX
    );
    assert_eq!(src.sizes(), [1; 4]);
}
