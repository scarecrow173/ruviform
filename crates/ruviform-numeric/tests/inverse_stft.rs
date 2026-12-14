//! Frozen `SciPy` fft/ifft and direct finite window-square reference values.
use ruviform_numeric::{
    Error,
    stft::{StftPlan, StftReconstruction, StftWorkspace},
    window::Window,
};

fn close(left: f64, right: f64) {
    assert!(
        left.is_finite() && (left - right).abs() <= 1e-10,
        "{left} != {right}"
    );
}
fn check(l: usize, h: usize, n: usize, shape: Window, weights: &[f64]) {
    let plan = StftPlan::with_fft_size(l, h, n, shape, 48_000).unwrap();
    let x: Vec<_> = (1..=i32::try_from(weights.len()).unwrap())
        .map(f64::from)
        .collect();
    let matrix = plan.stft(&mut StftWorkspace::new(&plan), &x).unwrap();
    let out = plan
        .inverse_overlap_add(matrix.re(), matrix.im(), weights.len())
        .unwrap();
    assert_eq!(out.samples.len(), weights.len());
    for (i, &den) in weights.iter().enumerate() {
        close(out.weight_sq[i], den);
        assert_eq!(out.is_covered(i), Some(den > 1e-12));
        if den > 1e-12 {
            close(out.samples[i], x[i]);
        } else {
            assert_eq!(out.samples[i].to_bits(), 0);
        }
    }
    assert_eq!(out.is_covered(weights.len()), None);
}

#[test]
fn finite_edges_fft_padding_and_gaps() {
    check(
        4,
        2,
        4,
        Window::Rectangular,
        &[1., 1., 2., 2., 2., 2., 1., 1.],
    );
    check(
        4,
        2,
        4,
        Window::Hann,
        &[0., 0.25, 1., 0.5, 1., 0.5, 1., 0.25],
    );
    check(3, 2, 4, Window::Rectangular, &[1., 1., 2., 1., 2., 1., 1.]);
    check(2, 3, 2, Window::Rectangular, &[1., 1., 0., 1., 1.]);
    check(1, 1, 1, Window::Rectangular, &[1., 1.]);
}

#[test]
fn processing_and_incomplete_tail() {
    let plan = StftPlan::new(4, 2, Window::Rectangular, 48_000).unwrap();
    let matrix = plan
        .stft(
            &mut StftWorkspace::new(&plan),
            &[0., 2., 4., 6., 8., 10., 99.],
        )
        .unwrap();
    let half = |v: &[f64]| v.iter().map(|x| x * 0.5).collect::<Vec<_>>();
    let out = plan
        .inverse_overlap_add(&half(matrix.re()), &half(matrix.im()), 6)
        .unwrap();
    assert_eq!(out.samples.len(), 6);
    assert_eq!(out.is_covered(0), Some(true));
    for (&sample, i) in out.samples.iter().zip(0..6) {
        close(sample, f64::from(i));
    }
}

#[test]
fn invalid_shapes_spectra_and_limits() {
    let plan = StftPlan::new(4, 2, Window::Rectangular, 48_000).unwrap();
    let inv = |r: &[f64], i: &[f64], max| plan.inverse_overlap_add(r, i, max);
    let empty = inv(&[], &[], 0).unwrap();
    assert_eq!((empty.samples.len(), empty.weight_sq.len()), (0, 0));
    let err = |result: Result<StftReconstruction, Error>, key| {
        assert_eq!(result.unwrap_err(), Error::InvalidValue(key));
    };
    let zero = [0.; 4];
    err(inv(&zero[..3], &zero, 4), "length");
    err(inv(&zero[..3], &zero[..3], 4), "length");
    err(inv(&zero, &zero, 0), "max_samples");
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        err(inv(&[v; 4], &zero, 4), "nonfinite");
    }
    for i in 0..4 {
        let mut im = zero;
        im[i] = 1.;
        err(inv(&zero, &im, 4), "hermitian");
    }
    err(inv(&[0., 1., 0., 0.], &zero, 4), "hermitian");
    err(inv(&[f64::MAX; 4], &zero, 4), "nonfinite");
    let huge = |hop| {
        StftPlan::new(1, hop, Window::Rectangular, 1)
            .unwrap()
            .inverse_overlap_add(&[0.; 2], &[0.; 2], usize::MAX)
    };
    err(huge(usize::MAX), "length");
    err(huge(usize::MAX - 1), "capacity");
}

#[test]
fn staged_fft_tolerates_real_forward_roundoff() {
    let plan = StftPlan::new(2048, 1024, Window::Rectangular, 48_000).unwrap();
    let x: Vec<f64> = (0..4096).map(|n| (f64::from(n) * 0.125).sin()).collect();
    let matrix = plan.stft(&mut StftWorkspace::new(&plan), &x).unwrap();
    let out = plan
        .inverse_overlap_add(matrix.re(), matrix.im(), x.len())
        .unwrap();
    for (a, b) in x.into_iter().zip(out.samples) {
        close(a, b);
    }
}
