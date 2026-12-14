#[test]
fn test_only_package() {
    assert_eq!(env!("CARGO_PKG_NAME"), "ruviform-test");
}

#[cfg(feature = "audio")]
#[test]
fn impulse_is_the_original_fixture() {
    use ruviform_test::audio::{
        fixture::{PcmFixture as TestFixture, PcmPattern, SampleRate},
        oracle::pcm_reference_block,
    };
    let fixture = TestFixture::new(
        SampleRate::new(48_000).unwrap(),
        1,
        PcmPattern::Impulse {
            period_frames: 4,
            amplitude: 0.5,
        },
    )
    .unwrap();
    let original: &ruviform_audio_test::pcm::PcmFixture = &fixture;
    let same: &TestFixture = original;
    let expected = [0.5_f32, 0., 0., 0., 0.5, 0., 0., 0.].map(f32::to_bits);
    let mut out = [0.; 8];
    fixture.fill(0, 8, &mut out).unwrap();
    assert_eq!(out.map(f32::to_bits), expected);
    assert_eq!(
        pcm_reference_block(same, 0, 8, 0)
            .into_iter()
            .map(f32::to_bits)
            .collect::<Vec<_>>(),
        expected
    );
    assert!(same.fill(0, 8, &mut out[..7]).is_err());
}
#[cfg(feature = "audio")]
#[test]
fn deterministic_is_not_real_execution() {
    use ruviform_test::{
        audio::virtual_clock::{JitterSpec, VirtualClock, VirtualClockConfig, VirtualClockDriver},
        evidence::{CaseResult, EnvironmentKind, RunMetadata, RunParameters, VerificationLevel},
    };
    use std::sync::Arc;
    let cfg = VirtualClockConfig {
        sample_rate: 48_000,
        epoch: 1,
        offset_ticks: 0,
        drift_ppm: 0,
        jitter: JitterSpec::DISABLED,
    };
    let mut driver = VirtualClockDriver::new(Arc::new(VirtualClock::new(cfg).unwrap()));
    driver.advance_frames(48);
    assert_eq!(
        (driver.clock().tick(), driver.clock().monotonic_nanos()),
        (48, 1_000_000)
    );
    driver.pause();
    driver.advance_frames(48);
    assert_eq!(
        (driver.clock().tick(), driver.clock().monotonic_nanos()),
        (48, 1_000_000)
    );
    let m = RunMetadata::deterministic(
        "clock",
        "manual",
        RunParameters {
            seed: 0,
            fixture_version: 1,
            clock_config: cfg,
        },
        "test",
        "sample",
    );
    let copy = RunMetadata::from_json(&m.to_json().unwrap()).unwrap();
    assert_eq!(copy.result, CaseResult::NotRun);
    assert_eq!(copy.level, VerificationLevel::OsL1);
    assert_eq!(copy.environment_kind, EnvironmentKind::DeterministicBackend);
}
#[cfg(feature = "audio")]
#[test]
fn device_and_midi_share_types() {
    let _: fn(
        ruviform_test::audio::device::DeviceSpec,
    ) -> ruviform_audio_test::backend::DeviceSpec = std::convert::identity;
    let _: fn(ruviform_audio_test::midi::MidiCue) -> ruviform_test::midi::trace::MidiCue =
        std::convert::identity;
}
#[cfg(feature = "ui")]
#[test]
fn fake_cannot_certify_pixels_or_native_input() {
    use ruviform_test::ui::{
        driver::FakeGuiTest,
        scenario::{
            ScenarioCapability, ScenarioDriver, ScenarioError, ScenarioVerdict, SemanticGuiTest,
        },
    };
    let fake = FakeGuiTest::new();
    assert_eq!(fake.driver(), ScenarioDriver::Fake);
    assert!(
        fake.require_capabilities(&[ScenarioCapability::SemanticAction].into())
            .is_ok()
    );
    for expected in [
        ScenarioCapability::VisualCapture,
        ScenarioCapability::RealOsPointerOrKeyboard,
    ] {
        assert!(
            matches!(fake.require_capabilities(&[expected].into()),Err(ScenarioError::Unsupported{capability,..}) if capability==expected)
        );
    }
    assert_eq!(ScenarioVerdict::Blocked.lane_status(), "not_run");
}
