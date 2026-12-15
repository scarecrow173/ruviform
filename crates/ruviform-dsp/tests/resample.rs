use ruviform_dsp::resample::LinearResampler;

#[test]
fn finite_step_beyond_the_addressable_input_stops_before_missing_taps() {
    let mut r = LinearResampler::new(f64::MAX).unwrap();
    let mut out = [-1.; 4];
    assert_eq!(r.process(&[11., 22., 33.], &mut out), (2, 1));
    assert_eq!(out, [11., -1., -1., -1.]);
    assert_eq!(r.process(&[33., 44., 55.], &mut out[1..]), (2, 0));
    assert_eq!(r.process(&[], &mut out[1..]), (0, 0));
    assert_eq!(r.process(&[55.], &mut out[1..]), (0, 0));
    assert_eq!(out, [11., -1., -1., -1.]);
    r.reset();
    assert_eq!(r.process(&[77., 88.], &mut out), (1, 1));
    assert_eq!(out, [77., -1., -1., -1.]);
}

#[test]
fn skipped_input_blocks_and_fractional_phase_have_the_same_output_as_one_shot() {
    let input = [0., 2., 4., 6., 8., 10., 12., 14., 16., 18.];
    let mut once = [0.; 4];
    let mut split = [0.; 4];
    for (step, wanted, count) in [(4.5, [0., 9., 0., 0.], 2), (0.5, [0., 1., 2., 3.], 4)] {
        once.fill(0.);
        split.fill(0.);
        let mut whole = LinearResampler::new(step).unwrap();
        assert_eq!(whole.process(&input, &mut once).1, count);
        let mut pieces = LinearResampler::new(step).unwrap();
        let (mut consumed, mut produced) = (0, 0);
        for end in [0, 1, 2, 4, 5, 6, input.len()] {
            let (n, m) = pieces.process(&input[consumed..end], &mut split[produced..]);
            consumed += n;
            produced += m;
        }
        assert_eq!((produced, split), (count, wanted));
        assert_eq!(split, once);
    }
}
