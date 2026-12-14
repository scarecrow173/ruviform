//! Relation approval, interval validity and measured resource limits are distinct.
use ruviform_audio::clock_sync::{Admission, BlockObservation, SyncGate, SyncStop};
use ruviform_media_core::{
    ClockDomainId, ClockEpochId, ClockEvidence, ClockGap, ClockGapKind, ClockRateModel,
    ClockRelation, ClockSyncRequest, DegradationConsent, DegradationKind, RelationFloor,
    SyncDegradationPolicy, SyncResourceBudget,
};

const DOMAIN: ClockDomainId = ClockDomainId::new(31);
const EPOCH: ClockEpochId = ClockEpochId::new(9);
fn request() -> ClockSyncRequest {
    ClockSyncRequest {
        required_relation: RelationFloor::EstimatedWithin {
            max_error_frames: 2,
        },
        budget: SyncResourceBudget {
            max_drift_ppm: 120,
            max_error_frames: 2,
            max_latency_frames: 0,
            max_buffer_frames: 0,
        },
        on_degrade: SyncDegradationPolicy::FailStop,
    }
}
fn relation(ppm: i64) -> ClockRelation {
    let model = ClockRateModel::tracked(5, 1, 1, ppm, 1, 100, 104).unwrap();
    ClockRelation::estimated(
        model,
        2,
        ClockEvidence::Measurement {
            observations: 4,
            span_ticks: 3,
        },
    )
    .unwrap()
}
fn block() -> BlockObservation {
    BlockObservation {
        domain: DOMAIN,
        epoch: EPOCH,
        ticks: 100..101,
        gap: None,
        latency_frames: Some(0),
        buffered_frames: 0,
    }
}
fn gate(ppm: i64) -> SyncGate<Vec<f64>> {
    SyncGate::new(DOMAIN, EPOCH, relation(ppm), request(), vec![])
}

#[test]
fn half_open_prefix_and_epoch_retirement() {
    for ppm in [120, -120] {
        let mut g = gate(ppm);
        let Admission::Derived(b) = g
            .admit(&BlockObservation {
                ticks: 100..106,
                ..block()
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(b.ticks, 100..104);
        assert_eq!(b.target_start, 105);
        assert_eq!(b.degradations, []);
        b.history.push(9.);
        assert_eq!(
            g.admit(&BlockObservation {
                ticks: 104..105,
                ..block()
            })
            .unwrap_err(),
            SyncStop::Range
        );
        assert_eq!(g.admit(&block()).unwrap_err(), SyncStop::Expired);
    }
    let mut g = gate(0);
    assert_eq!(
        g.admit(&BlockObservation {
            ticks: 99..101,
            ..block()
        })
        .unwrap_err(),
        SyncStop::Range
    );
    let mut g = gate(0);
    let new_epoch = ClockEpochId::new(10);
    assert_eq!(
        g.admit(&BlockObservation {
            epoch: new_epoch,
            ..block()
        })
        .unwrap_err(),
        SyncStop::Epoch
    );
    assert_eq!(g.admit(&block()).unwrap_err(), SyncStop::Expired);
    let mut fresh = SyncGate::new(DOMAIN, new_epoch, relation(0), request(), Vec::<f64>::new());
    let Admission::Derived(b) = fresh
        .admit(&BlockObservation {
            epoch: new_epoch,
            ..block()
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(b.history.len(), 0);
}

#[test]
fn latency_gap_and_buffer_are_not_relation_downgrades() {
    for ppm in [121, -121] {
        assert_eq!(gate(ppm).admit(&block()).unwrap_err(), SyncStop::Relation);
        let mut r = request();
        r.on_degrade = SyncDegradationPolicy::DegradeWithExplicitConsent(DegradationConsent::new(
            vec![DegradationKind::RelationDowngrade],
            2,
        ));
        let mut g = SyncGate::new(DOMAIN, EPOCH, relation(ppm), r, ());
        let Admission::Derived(b) = g.admit(&block()).unwrap() else {
            panic!()
        };
        assert_eq!(b.degradations, [DegradationKind::RelationDowngrade]);
        assert_eq!(
            g.admit(&BlockObservation {
                ticks: 101..102,
                latency_frames: Some(1),
                ..block()
            })
            .unwrap_err(),
            SyncStop::Latency
        );
    }
    let mut g = gate(0);
    assert_eq!(
        g.admit(&BlockObservation {
            latency_frames: None,
            ..block()
        })
        .unwrap_err(),
        SyncStop::UnknownLatency
    );
    assert_eq!(g.status().latency_frames, None);
    assert_eq!(
        gate(0)
            .admit(&BlockObservation {
                buffered_frames: 1,
                ..block()
            })
            .unwrap_err(),
        SyncStop::Buffer
    );
    let mut g = gate(0);
    let gap = ClockGap {
        at_source_ticks: 100,
        ticks: 1,
        kind: ClockGapKind::MissingTimestamps,
    };
    assert_eq!(
        g.admit(&BlockObservation {
            gap: Some(gap),
            ..block()
        })
        .unwrap_err(),
        SyncStop::Gap
    );
    assert_eq!(g.status().gaps, [gap]);
    assert_eq!(g.admit(&block()).unwrap_err(), SyncStop::Expired);
}

#[test]
fn native_only_and_aligned_do_not_create_a_conversion() {
    let mut r = request();
    r.required_relation = RelationFloor::NativeOnly;
    let mut g = SyncGate::new(DOMAIN, EPOCH, relation(3000), r, ());
    assert!(matches!(g.admit(&block()), Ok(Admission::Native)));
    let mut g = SyncGate::new(
        DOMAIN,
        EPOCH,
        ClockRelation::try_aligned(DOMAIN, DOMAIN),
        request(),
        (),
    );
    assert!(matches!(g.admit(&block()), Ok(Admission::Aligned { .. })));
}

#[test]
fn admitted_ratio_uses_distinct_pcm_and_never_reuses_old_history() {
    use ruviform_numeric::resample::{RatioSpan, VariableResampler};
    let mut limits = request();
    limits.budget.max_buffer_frames = 128;
    limits.budget.max_latency_frames = 64;
    let model = ClockRateModel::tracked(0, 160, 147, 120, 1, 0, 128).unwrap();
    let measured = ClockRelation::estimated(
        model,
        1,
        ClockEvidence::Measurement {
            observations: 128,
            span_ticks: 127,
        },
    )
    .unwrap();
    let new_gate = |epoch| {
        SyncGate::new(
            DOMAIN,
            epoch,
            measured,
            limits.clone(),
            None::<VariableResampler>,
        )
    };
    let mut gate = new_gate(EPOCH);
    let observed = BlockObservation {
        epoch: EPOCH,
        domain: DOMAIN,
        ticks: 0..64,
        latency_frames: Some(50),
        buffered_frames: 64,
        gap: None,
    };
    let native = [16_777_217.0; 64];
    let saved = native;
    let mut derived = [0.; 256];
    let convert = |gate: &mut SyncGate<Option<VariableResampler>>,
                   obs: &BlockObservation,
                   pcm: &[f64],
                   output: &mut [f64]| {
        let Admission::Derived(admitted) = gate.admit(obs).unwrap() else {
            panic!()
        };
        let (num, den) = admitted.input_step().unwrap();
        let span = RatioSpan {
            output_end: 256,
            input_num: u64::try_from(num).unwrap(),
            input_den: u64::try_from(den).unwrap(),
        };
        // This fixture has zero offset and a single constant-ratio epoch.
        let resampler = admitted
            .history
            .get_or_insert_with(|| VariableResampler::new((0, 1), &[span], 64, 8).unwrap());
        resampler.push(pcm, output).unwrap()
    };
    let n = convert(&mut gate, &observed, &native, &mut derived);
    assert!(n > 0 && derived[..n].iter().all(|v| v.abs() > 1.));
    assert_eq!(native.map(f64::to_bits), saved.map(f64::to_bits));
    let gap = ClockGap {
        at_source_ticks: 64,
        ticks: 1,
        kind: ClockGapKind::Overload,
    };
    assert!(matches!(
        gate.admit(&BlockObservation {
            ticks: 64..128,
            gap: Some(gap),
            ..observed.clone()
        }),
        Err(SyncStop::Gap)
    ));
    assert!(matches!(gate.admit(&observed), Err(SyncStop::Expired)));
    let epoch = ClockEpochId::new(10);
    let mut recovered = new_gate(epoch);
    let count = convert(
        &mut recovered,
        &BlockObservation { epoch, ..observed },
        &[0.; 64],
        &mut derived,
    );
    assert_eq!(n, count);
    assert!(derived[..count].iter().all(|v| v.abs() <= f64::EPSILON));
}
