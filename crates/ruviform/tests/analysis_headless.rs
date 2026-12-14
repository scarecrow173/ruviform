use ruviform::{
    audio::{analysis::SpectrumAnalyzer, dsp::Window},
    media::codec::{avi, symphonia},
    numeric::fft::Fft,
};

#[test]
fn analysis_preserves_both_precision_contracts() {
    for cap in [avi::capabilities(), symphonia::capabilities()] {
        assert!(cap.can_demux());
        assert!(!cap.can_mux());
    }
    assert!(SpectrumAnalyzer::new(3, Window::Rectangular).is_err());
    let mut analyzer = SpectrumAnalyzer::new(4, Window::Rectangular).unwrap();
    analyzer.process(&[1.; 4]);
    let bins = analyzer.magnitudes();
    assert_eq!(bins.len(), 3);
    for (x, want) in bins.iter().zip([4., 0., 0.]) {
        assert!((x - want).abs() < 1e-6);
    }
    let impulse = 1. + 2_f64.powi(-40);
    let mut real = [impulse, 0., 0., 0.];
    let mut imag = [0.; 4];
    Fft::new(4)
        .unwrap()
        .transform(&mut real, &mut imag, false)
        .unwrap();
    assert!(real.iter().all(|x| (x - impulse).abs() < 1e-14));
    assert!(imag.iter().all(|x| x.abs() < 1e-14));
}
