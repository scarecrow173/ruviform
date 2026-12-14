#![cfg(feature = "numeric")]

use ruviform::numeric::{
    Error,
    correlation::{CorrelationPlan, CorrelationWorkspace, NccCurve, ncc},
    stft::{StftMatrix, StftPlan, StftWorkspace, stft},
    window::Window,
};

#[test]
fn full_matrix_and_prepared_frame_keep_the_f64_impulse() -> Result<(), Error> {
    let amplitude = 1.0 + 2_f64.powi(-40);
    // The fifth sample cannot form a complete frame.
    let input = [amplitude, 0.0, 0.0, 0.0, 7.0];
    let matrix: StftMatrix = stft(&input, 4, 4, Window::Rectangular, 48_000)?;
    assert_eq!(matrix.frames(), 1);
    assert_eq!(matrix.fft_size(), 4);
    let plan = StftPlan::new(4, 4, Window::Rectangular, 48_000)?;
    let mut work = StftWorkspace::new(&plan);
    let (mut re, mut im) = ([0.0; 4], [0.0; 4]);
    plan.frame_into(&mut work, &input, 0, &mut re, &mut im)?;
    for real in [matrix.re(), re.as_slice()] {
        assert!(real.iter().all(|x| (x - amplitude).abs() < 1e-14));
    }
    for imag in [matrix.im(), im.as_slice()] {
        assert!(imag.iter().all(|x| x.abs() < 1e-14));
    }
    assert_eq!(
        plan.frame_into(&mut work, &input, 1, &mut re, &mut im),
        Err(Error::InvalidValue("frame"))
    );
    assert!(matches!(
        StftPlan::new(4, 0, Window::Rectangular, 48_000),
        Err(Error::InvalidValue("hop"))
    ));
    Ok(())
}

#[test]
fn correlation_distinguishes_silence_from_orthogonality() -> Result<(), Error> {
    let template = [1.0, 0.0];
    let signal = [0.0, 0.0, 1.0, 0.0, -1.0, 0.0];
    let values = ncc(&template, &signal, 4)?;
    let plan = CorrelationPlan::new_ncc(template.len(), signal.len())?;
    let mut work = CorrelationWorkspace::new(&plan);
    let curve: NccCurve<'_> = plan.ncc(&mut work, &template, &signal, 4)?;
    // At lag k, the first template sample aligns to signal[k].
    for observed in [values.as_slice(), curve.values] {
        assert_eq!(observed.len(), 5);
        for (actual, want) in observed.iter().zip([0.0, 0.0, 1.0, 0.0, -1.0]) {
            assert!((actual - want).abs() < 1e-12);
        }
    }
    assert!(curve.window_energy[0].abs() < 1e-12);
    assert!((curve.window_energy[1] - 1.0).abs() < 1e-12);
    Ok(())
}
