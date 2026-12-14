//! Exact cumulative phase independent of PCM and output partition boundaries.
use ruviform_numeric::resample::{RatioSpan, VariableResampler};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn schedule(rate: u64, ppm: i32, split: u64) -> [RatioSpan; 2] {
    let span = |output_end, drift: i32| RatioSpan {
        output_end,
        input_num: rate * 1_000_000,
        input_den: 48_000 * u64::try_from(1_000_000 + drift).unwrap(),
    };
    [span(split, ppm), span(split + 3 * split, -ppm)]
}

fn convert(signal: &[f64], schedule: &[RatioSpan; 2], sizes: &[usize], chunk: usize) -> Vec<f64> {
    let mut converter =
        VariableResampler::new((0, 1), schedule, *sizes.iter().max().unwrap(), chunk).unwrap();
    let mut out = vec![0.; converter.output_capacity()];
    let mut result = Vec::new();
    let mut offset = 0;
    let [first, second] = *schedule;
    let check = |current: &VariableResampler| {
        let output = current.output_len();
        let (position, scale) = current.phase();
        // Two original (not reduced) rational terms. Use the common
        // scale after base-rate cancellation to keep the oracle narrow.
        let common = 48_000;
        let before = u128::from(first.input_den / common);
        let after = u128::from(second.input_den / common);
        let step_scale = u128::from(first.input_num / 1000);
        let numerator = u128::from(output.min(first.output_end)) * step_scale * after
            + u128::from(output.saturating_sub(first.output_end)) * step_scale * before;
        assert_eq!(position * 48 * before * after, numerator * scale);
    };
    for &size in sizes.iter().cycle() {
        if offset == signal.len() {
            break;
        }
        let end = (offset + size).min(signal.len());
        let n = converter.push(&signal[offset..end], &mut out).unwrap();
        result.extend_from_slice(&out[..n]);
        offset = end;
        check(&converter);
    }
    let n = converter.finish(&mut out).unwrap();
    result.extend_from_slice(&out[..n]);
    check(&converter);
    let (position, scale) = converter.phase();
    assert!(position >= signal.len() as u128 * scale);
    let next = u128::from(second.input_num) * scale / u128::from(second.input_den);
    assert!(position - next < signal.len() as u128 * scale);
    result
}
#[test]
fn partition_and_exact_displacement() {
    for rate in [44_100, 48_000] {
        let mut signal = vec![0.; usize::try_from(rate / 10).unwrap()];
        signal[1000] = 1.;
        for ppm in [0, 120, -120, 2000, -2000] {
            let spans = schedule(rate, ppm, 2400);
            let reference = convert(&signal, &spans, &[512], 512);
            let peak = reference
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0;
            let expected =
                (1000 * spans[0].input_den + spans[0].input_num / 2) / spans[0].input_num;
            assert_eq!(peak as u64, expected);
            for sizes in [&[1][..], &[512][..], &[31, 227, 7, 819, 2][..]] {
                for chunk in [1, 37, 512] {
                    let out = convert(&signal, &spans, sizes, chunk);
                    assert!(
                        out.iter()
                            .map(|x| x.to_bits())
                            .eq(reference.iter().map(|x| x.to_bits()))
                    );
                }
            }
        }
    }
}

#[test]
fn sign_reversal_does_not_cancel_to_an_integer() {
    let schedule = schedule(44100, 120, 48000);
    let pcm = vec![0.; 88_200];
    let mut r = VariableResampler::new((0, 1), &schedule, pcm.len(), 31).unwrap();
    let mut out = vec![0.; r.output_capacity()];
    let n = r.push(&pcm, &mut out).unwrap();
    assert_eq!(n + r.finish(&mut out).unwrap(), 96_000);
    let (p, q) = r.phase();
    assert_eq!(p * 89_285_713, 7_875_000_000_000 * q);
}

#[test]
fn rt_capacity_errors_retry_and_reset_preserve_exact_history() {
    let spans = schedule(44_100, 120, 64);
    let mut r = VariableResampler::new((1, 3), &spans, 128, 8).unwrap();
    let mut out = [-123.; 256];
    let signal = std::array::from_fn::<_, 128, _>(|i| f64::from(u8::try_from(i).unwrap()));
    let mut expected = [0.; 256];
    let needed = r.push_needed(128).unwrap();
    let total = r.push(&signal, &mut expected).unwrap();
    let finish = r.finish_needed().unwrap();
    r.finish(&mut expected[total..]).unwrap();
    assert_no_alloc::assert_no_alloc(|| {
        r.reset();
        assert!(r.push(&signal, &mut out[..needed - 1]).is_err());
        assert_eq!((r.input_len(), r.output_len()), (0, 0));
        assert!(out.iter().all(|x| x.to_bits() == (-123_f64).to_bits()));
        assert_eq!(r.push(&signal, &mut out[..needed]).unwrap(), needed);
        let before = r.phase();
        assert!(r.finish(&mut out[needed..needed + finish - 1]).is_err());
        assert_eq!(r.phase(), before);
        assert!(
            out[needed..]
                .iter()
                .all(|x| x.to_bits() == (-123_f64).to_bits())
        );
        assert_eq!(r.finish(&mut out[needed..]).unwrap(), finish);
        assert!(
            out[..needed + finish]
                .iter()
                .map(|x| x.to_bits())
                .eq(expected[..needed + finish].iter().map(|x| x.to_bits()))
        );
        r.reset();
        let n = r.push(&[0.; 128], &mut out).unwrap();
        assert!(out[..n].iter().all(|v| v.abs() <= f64::EPSILON));
    });
}

#[test]
fn invalid_steps_capacity_schedule_and_phase_fail_before_consumption() {
    for (n, d) in [(0, 1), (1, 0), (1, 3), (3, 1)] {
        assert!(
            VariableResampler::new(
                (0, 1),
                &[RatioSpan {
                    output_end: 1,
                    input_num: n,
                    input_den: d
                }],
                1,
                1
            )
            .is_err()
        );
    }
    let large = RatioSpan {
        output_end: u64::MAX,
        input_num: u64::MAX - 1,
        input_den: u64::MAX,
    };
    assert!(VariableResampler::new((1, 2), &[large], 1, 1).is_err());
    let span = RatioSpan {
        output_end: 4,
        input_num: 1,
        input_den: 1,
    };
    let mut r = VariableResampler::new((0, 1), &[span], 16, 4).unwrap();
    let mut out = [42.; 16];
    assert!(r.push(&[1.; 8], &mut out).is_err());
    assert!(r.push(&[f64::NAN], &mut out).is_err());
    assert_eq!((r.input_len(), r.output_len(), r.phase()), (0, 0, (0, 1)));
}
