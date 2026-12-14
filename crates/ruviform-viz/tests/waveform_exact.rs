//! Exact measurements never mix PCM outside a bin with its complete interior.
use ruviform_exec::CancellationToken;
use ruviform_viz::{
    ExactViewBudget, LodConfig, PcmBlock, Result, SliceWaveform, ViewBin, VizError, WaveformInfo,
    WaveformLod, WaveformSeries, WaveformSource,
};
use std::sync::{Arc, Mutex};

const LIMIT: ExactViewBudget = ExactViewBudget {
    max_bins: 100,
    max_bytes: 65536,
    max_pcm_frames: 120,
};
struct Recorder {
    pcm: SliceWaveform,
    reads: Mutex<Vec<(u64, usize)>>,
    token: Option<CancellationToken>,
}
impl Recorder {
    fn new(channels: usize, values: Vec<f64>) -> Self {
        Self {
            pcm: SliceWaveform::new(48000, channels, values).unwrap(),
            reads: Mutex::new(Vec::new()),
            token: None,
        }
    }
    fn reads(&self) -> Vec<(u64, usize)> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }
}
impl WaveformSource for Recorder {
    fn info(&self) -> WaveformInfo {
        self.pcm.info()
    }
    fn read(&self, start: u64, n: usize) -> Result<PcmBlock> {
        self.reads.lock().unwrap().push((start, n));
        if let Some(token) = &self.token {
            token.cancel();
        }
        self.pcm.read(start, n)
    }
}

fn build(src: Arc<dyn WaveformSource>) -> WaveformSeries {
    let cfg = LodConfig {
        base_bucket: 4,
        levels: 3,
        read_chunk: 2,
    };
    let lod = WaveformLod::build_shared(&src, &cfg, None, None).unwrap();
    WaveformSeries::with_lod(src, lod)
}

#[test]
fn peaks_outside_bins_are_excluded_without_changing_the_drawing_view() {
    let src = Arc::new(Recorder::new(
        1,
        vec![9., 1., 2., 3., 6., 0., 0., 0., 5., 8., 0., 0.],
    ));
    let series = build(src.clone());
    src.reads();
    let approximate = series.view(0, 1, 9, 2).unwrap();
    assert_eq!(approximate[0].bucket.max.to_bits(), 9f64.to_bits());
    assert_eq!(approximate[1].bucket.count, 8);
    let out = series.view_exact(0, 1, 9, 2, LIMIT, None).unwrap();
    assert_eq!(out[0].bucket.count, 4);
    assert_eq!(out[0].bucket.max.to_bits(), 6f64.to_bits());
    assert_eq!(out[1].bucket.max.to_bits(), 5f64.to_bits());
    assert_eq!(out[1].bucket.count, 4);
    assert_eq!(
        src.reads(),
        [(1, 2), (3, 1), (4, 1), (5, 2), (7, 1), (8, 1)]
    );
    series
        .view_exact(
            0,
            0,
            12,
            1,
            ExactViewBudget {
                max_pcm_frames: 0,
                ..LIMIT
            },
            None,
        )
        .unwrap();
    assert_eq!(src.reads(), []);
}

#[test]
fn compare_both_channels_tail_partial_short_and_empty_bins() {
    let pcm: Vec<f64> = (0..35)
        .flat_map(|i| {
            let v = f64::from(i - 20) / 7.;
            [
                if i % 7 == 0 { f64::NAN } else { v },
                if i < 16 { f64::INFINITY } else { -v },
            ]
        })
        .collect();
    let src = Arc::new(Recorder::new(2, pcm.clone()));
    let series = build(src.clone());
    src.reads();
    let direct = WaveformSeries::on_demand(Arc::new(SliceWaveform::new(48000, 2, pcm).unwrap()));
    for ch in 0..2 {
        for start in [0, 1, 4, 7, 35] {
            for end in [3, 10, 32, 35, 50] {
                for bins in [1, 2, 3, 48] {
                    let actual = series
                        .view_exact(ch, start, end, bins, LIMIT, None)
                        .unwrap();
                    let expected = direct.view(ch, start, end, bins).unwrap();
                    for (a, b) in actual.iter().zip(expected) {
                        assert_eq!(
                            (a.start, a.end, a.bucket.count),
                            (b.start, b.end, b.bucket.count)
                        );
                        assert!(a.bucket.coverage(a.end - a.start) <= 1.);
                        if b.bucket.count == 0 {
                            assert!(
                                a.bucket.min.is_nan()
                                    && a.bucket.max.is_nan()
                                    && a.bucket.rms.is_nan()
                            );
                        } else {
                            assert_eq!(a.bucket.min.to_bits(), b.bucket.min.to_bits());
                            assert_eq!(a.bucket.max.to_bits(), b.bucket.max.to_bits());
                            assert!(
                                (a.bucket.rms - b.bucket.rms).abs()
                                    <= 1e-12 * b.bucket.rms.abs().max(1.)
                            );
                        }
                    }
                    let reads = src.reads();
                    assert!(reads.iter().all(|&(_, n)| n <= 2));
                    assert!(reads.iter().map(|&(_, n)| n).sum::<usize>() <= bins * 6);
                    assert!(reads.windows(2).all(|w| w[0].0 + w[0].1 as u64 <= w[1].0));
                }
            }
        }
    }
}

#[test]
fn validate_budgets_before_any_read_and_dont_trust_matching_shape() {
    let src = Arc::new(Recorder::new(1, vec![2.; 16]));
    let other = build(Arc::new(Recorder::new(1, vec![9.; 16])));
    let series = WaveformSeries::with_lod(src.clone(), other.lod().unwrap().clone());
    for budget in [
        ExactViewBudget {
            max_bins: 1,
            ..LIMIT
        },
        ExactViewBudget {
            max_bytes: 2 * size_of::<ViewBin>() + 15,
            ..LIMIT
        },
        ExactViewBudget {
            max_pcm_frames: 15,
            ..LIMIT
        },
    ] {
        assert!(matches!(
            series.view_exact(0, 0, 16, 2, budget, None),
            Err(VizError::Invalid(_))
        ));
    }
    assert_eq!(src.reads(), []);
    let values = series.view_exact(0, 0, 16, 2, LIMIT, None).unwrap();
    assert_eq!(values[0].bucket.max.to_bits(), 2f64.to_bits());
    assert_eq!(src.reads().len(), 8);
    let token = CancellationToken::new();
    let mut cancelling = Recorder::new(1, vec![2.; 4]);
    cancelling.token = Some(token.clone());
    let series = WaveformSeries::on_demand(Arc::new(cancelling));
    assert!(matches!(
        series.view_exact(0, 0, 4, 1, LIMIT, Some(&token)),
        Err(VizError::Cancelled)
    ));
}
