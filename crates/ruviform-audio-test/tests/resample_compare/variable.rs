//! Same source positions for one-stage sinc and static polyphase followed
//! by a variable fractional delay. No setup or signal synthesis in timings.
use ruviform_numeric::resample::{RatioSpan, ResamplePlan, VariableResampler};
use std::f64::consts::TAU;
use std::time::Instant;

fn tone(t: f64) -> f64 {
    0.3 * (TAU * 440. * t).sin() + 0.2 * (TAU * 5000. * t).sin() + 0.1 * (TAU * 15000. * t).sin()
}
fn prepare(source: u32, target: u32, ppm: i32, chunk: usize) -> VariableResampler {
    let span = |multiple: u64, correction: i32| RatioSpan {
        output_end: u64::from(target) * multiple,
        input_num: u64::from(source) * 1_000_000,
        input_den: u64::from(target) * u64::try_from(1_000_000 + correction).unwrap(),
    };
    VariableResampler::new((0, 1), &[span(1, ppm), span(3, -ppm)], 819, chunk).unwrap()
}
fn render(
    converter: &mut VariableResampler,
    input: &[f64],
    out: &mut [f64],
    sizes: &[usize],
) -> usize {
    let mut consumed = 0;
    let mut written = 0;
    for &n in sizes.iter().cycle() {
        if consumed == input.len() {
            break;
        }
        let end = input.len().min(consumed + n);
        written += converter
            .push(&input[consumed..end], &mut out[written..])
            .unwrap();
        consumed = end;
    }
    written + converter.finish(&mut out[written..]).unwrap()
}
fn error(out: &[f64], rate: u32, ppm: i32, alias: bool) -> (f64, f64) {
    let mut mean = 0.;
    let mut peak = 0_f64;
    let cut = rate as usize;
    for (k, &v) in out.iter().enumerate().skip(128).take(out.len() - 256) {
        // Independent piecewise sum in source seconds.
        let first = k.min(cut) as f64 / (1. + f64::from(ppm) * 1e-6);
        let second = k.saturating_sub(cut) as f64 / (1. - f64::from(ppm) * 1e-6);
        let ideal = if alias {
            0.
        } else {
            tone((first + second) / f64::from(rate))
        };
        let d = v - ideal;
        peak = peak.max(d.abs());
        mean += d * d;
    }
    ((mean / (out.len() - 256) as f64).sqrt(), peak)
}
fn compare(source: u32, target: u32, ppm: i32, alias: bool) {
    let input: Vec<_> = (0..2 * source)
        .map(|i| {
            let t = f64::from(i) / f64::from(source);
            if alias {
                (TAU * 23500. * t).sin()
            } else {
                tone(t)
            }
        })
        .collect();
    let mut direct = prepare(source, target, ppm, 31);
    let base = ResamplePlan::new(source, target).unwrap();
    let mut delay = prepare(target, target, ppm, 31);
    let mut scratch = vec![0.; base.output_len(input.len()).unwrap()];
    let mut first = vec![0.; 2 * target as usize + 8];
    let mut second = first.clone();
    let start = Instant::now();
    let one = render(&mut direct, &input, &mut first, &[31, 227, 7, 819, 2]);
    let middle = Instant::now();
    base.resample_into(&input, &mut scratch).unwrap();
    let two = render(&mut delay, &scratch, &mut second, &[31, 227, 7, 819, 2]);
    let end = Instant::now();
    assert_eq!(one, 2 * target as usize);
    assert_eq!(one, two);
    let (p, q) = direct.phase();
    let (r, s) = delay.phase();
    assert_eq!(p * s * u128::from(target), r * q * u128::from(source));
    let (r1, m1) = error(&first[..one], target, ppm, alias);
    let (r2, m2) = error(&second[..two], target, ppm, alias);
    eprintln!(
        "variable {source}->{target} ppm={ppm} alias={alias} direct=({r1:.6e},{m1:.6e},{}us,{}B) staged=({r2:.6e},{m2:.6e},{}us,{}B+{}B scratch) base_radius={}",
        middle.duration_since(start).as_micros(),
        direct.memory_bytes(),
        end.duration_since(middle).as_micros(),
        base.memory_bytes() + delay.memory_bytes(),
        scratch.len() * size_of::<f64>(),
        base.radius()
    );
    assert!(r1 < 0.002 && m1 < 0.005 && r2 < 0.002 && m2 < 0.005);
}

#[test]
fn variable_step_comparison() {
    for rate in [44_100, 48_000] {
        for ppm in [0, 120, -120, 2000, -2000] {
            compare(rate, 48_000, ppm, false);
        }
    }
    compare(48_000, 44_100, 120, true);
}

#[test]
fn independent_read_and_write_partitions_on_both_candidates() {
    let source = 44_100;
    let target = 48_000;
    let input: Vec<_> = (0..2 * source)
        .map(|i| tone(f64::from(i) / f64::from(source)))
        .collect();
    let base = ResamplePlan::new(source, target).unwrap();
    let nominal = base.resample(&input).unwrap();
    let mut reference = vec![vec![0.; 96_000]; 2];
    for (pass, (sizes, chunk)) in [
        (&[512][..], 1),
        (&[1][..], 512),
        (&[31, 227, 7, 819, 2][..], 37),
    ]
    .into_iter()
    .enumerate()
    {
        let mut streaming = base.streaming(819).unwrap();
        let mut middle = vec![0.; 96_000];
        let (mut i, mut o) = (0, 0);
        for &size in sizes.iter().cycle() {
            if i == input.len() {
                break;
            }
            let stop = (i + size).min(input.len());
            o += streaming.push(&input[i..stop], &mut middle[o..]).unwrap();
            i = stop;
        }
        o += streaming.finish(&mut middle[o..]).unwrap();
        assert_eq!(o, 96_000);
        assert!(
            middle
                .iter()
                .map(|x| x.to_bits())
                .eq(nominal.iter().map(|x| x.to_bits()))
        );
        for (lane, (rate, samples)) in [(source, input.as_slice()), (target, middle.as_slice())]
            .into_iter()
            .enumerate()
        {
            let mut converter = prepare(rate, target, 120, chunk);
            let mut output = vec![0.; 96_000];
            assert_eq!(render(&mut converter, samples, &mut output, sizes), 96_000);
            if pass == 0 {
                reference[lane] = output;
            } else {
                assert!(
                    output
                        .iter()
                        .map(|x| x.to_bits())
                        .eq(reference[lane].iter().map(|x| x.to_bits()))
                );
            }
        }
    }
}
