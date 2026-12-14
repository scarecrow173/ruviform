//! Independent frame grid, including u64 origins which lose precision in f64.
use ruviform_audio::clock_sync::{ClockPair, FitMethod, calibrate};
use ruviform_audio_test::{
    clock_intervals::detect_gaps,
    clock_sync::{catalog, run_scenario},
};
use ruviform_media_core::{ClockEpochId, ClockRateModel, ClockRelation};

fn series(origin: u64) -> Vec<ClockPair> {
    (0..32)
        .map(|i| ClockPair {
            source: origin + 100_000 * i,
            target: origin + 100_012 * i,
            epoch: ClockEpochId::new(1),
        })
        .collect()
}

#[test]
fn subtract_before_conversion_and_hold_out_the_tail() {
    for origin in [0, (1 << 63) + 1] {
        let mut points = series(origin);
        let fit = calibrate(&points, 48000, 48000, 2).unwrap();
        assert_eq!(fit.method, FitMethod::Cumulative);
        assert!(fit.max_error_frames < 1e-8);
        let ClockRelation::Estimated { model, .. } = fit.relation else {
            panic!()
        };
        let ClockRateModel::Tracked {
            drift_ppm_num,
            drift_ppm_den,
            ..
        } = model
        else {
            panic!()
        };
        assert_eq!(i128::from(drift_ppm_num), 120 * i128::from(drift_ppm_den));
        for p in &points[16..] {
            assert_eq!(model.map_ticks(p.source), Some(i128::from(p.target)));
        }
        assert_eq!(model.map_ticks(points[31].source + 1), None);
        points[31].target += 17;
        assert!(calibrate(&points, 48000, 48000, 2).is_none());
    }
}

#[test]
fn reject_cross_epoch_descents_and_overlong_deltas() {
    let mut points = series(0);
    for p in &mut points[16..] {
        p.epoch = ClockEpochId::new(2);
    }
    assert!(calibrate(&points, 48000, 48000, 2).is_none());
    assert_eq!(
        calibrate(&points[16..], 48000, 48000, 2).unwrap().epoch,
        ClockEpochId::new(2)
    );
    let mut points = series(0);
    points[31].source = 1;
    assert!(calibrate(&points, 48000, 48000, 2).is_none());
    points[31].source = 1 << 54;
    assert!(calibrate(&points, 48000, 48000, 2).is_none());
}

#[test]
fn catalog_has_no_cross_gap_or_extrapolated_evidence() {
    let cases = catalog();
    assert_eq!(cases.len(), 9);
    for scenario in cases {
        let run = run_scenario(&scenario);
        let mut eligible = 0;
        for series in &run.series {
            let detection = detect_gaps(series);
            let mut begin = 0;
            for (i, end) in detection
                .cuts
                .iter()
                .map(|cut| cut.cut_index)
                .chain([series.samples.len()])
                .enumerate()
            {
                let points = series.samples[begin..end]
                    .iter()
                    .map(|p| ClockPair {
                        source: p.stamp.ticks,
                        target: p.engine_frame,
                        epoch: ClockEpochId::new(i as u64),
                    })
                    .collect::<Vec<_>>();
                begin = end;
                if points.len() < 4 {
                    continue;
                }
                // The negative-offset fixture initially saturates at zero.
                // Do not admit that ambiguous prefix into a fit.
                let mut points = points.as_slice();
                if points[1].source == 0 {
                    assert!(
                        calibrate(points, series.sample_rate, run.reference_rate, 64).is_none()
                    );
                    points = &points[points.partition_point(|p| p.source == 0)..];
                    if points.len() < 4 {
                        continue;
                    }
                }
                let fit = calibrate(points, series.sample_rate, run.reference_rate, 64)
                    .unwrap_or_else(|| panic!("{} interval {i}", run.name));
                let ClockRelation::Estimated { model, .. } = fit.relation else {
                    panic!()
                };
                let last = points.last().unwrap().source;
                assert_eq!(model.map_ticks(last + 1), None);
                for point in points {
                    assert!(
                        model
                            .map_ticks(point.source)
                            .unwrap()
                            .abs_diff(i128::from(point.target))
                            <= 64
                    );
                }
                eligible += 1;
            }
        }
        assert!(eligible > 0, "{}", run.name);
    }
}
