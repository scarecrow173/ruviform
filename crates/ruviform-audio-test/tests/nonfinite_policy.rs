//! Issue #1171 representative non-finite policy tests.
//!
//! Production boundaries are driven through their public contracts and
//! compared with the independent oracle implementations in
//! `ruviform_audio_test::oracle` — never with expectations derived from the
//! production scan or FIR kernel.

mod backend_support;

use std::sync::Arc;

use backend_support::{out_config, output_only_spec, test_clock};
use ruviform_audio::{Graph, SessionNonFiniteConfig};
use ruviform_audio_core::{AudioBufferViewMut, NonFinitePolicy};
use ruviform_audio_test::backend::ScriptedBackend;
use ruviform_audio_test::oracle::{
    PcmNonFiniteDetailedScanExpectation, pcm_assert_f32_value_classes,
    pcm_expect_nonfinite_detailed_scan_f32, pcm_expect_nonfinite_detailed_scan_f64,
    pcm_expect_nonfinite_device_output, pcm_expect_nonfinite_input, pcm_reference_fir_block,
};
use ruviform_audio_test::pipeline::PlaybackPipeline;
use ruviform_dsp::{
    FirFilter, NonFiniteApplyError, NonFiniteScan, NonFiniteScanDetails, NonFiniteStageBoundary,
    scan_planar_f32_detailed, scan_planar_f64_detailed,
};
use ruviform_rt::RtContext;

fn assert_scan_matches_oracle(
    scan: NonFiniteScan,
    expected: ruviform_audio_test::oracle::PcmNonFiniteScanExpectation,
) {
    assert_eq!(scan.frames, expected.frames);
    assert_eq!(scan.channels, expected.channels);
    assert_eq!(scan.non_finite_samples, expected.affected_samples);
    assert_eq!(scan.first_sample, expected.first_sample);
}

fn assert_detailed_scan_matches_oracle(
    details: &NonFiniteScanDetails,
    expected: &PcmNonFiniteDetailedScanExpectation,
) {
    assert_scan_matches_oracle(details.scan, expected.scan);
    assert_eq!(details.kind_counts.nan, expected.nan_samples);
    assert_eq!(
        details.kind_counts.positive_infinity,
        expected.positive_infinity_samples
    );
    assert_eq!(
        details.kind_counts.negative_infinity,
        expected.negative_infinity_samples
    );
    assert_eq!(details.locations, expected.locations);
}

#[test]
fn detailed_scan_matches_independent_oracle_and_feeds_consumer_mapping() {
    // 4 frames, 2 channels. Planar memory order is [ch0 f0..f3, ch1 f0..f3].
    let samples32 = [
        0.25,
        f32::NAN,
        -0.0,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(1),
        0.5,
        f32::from_bits(0x7fc0_0001),
    ];
    let details32 = scan_planar_f32_detailed(&samples32, 2).unwrap();
    let expected32 = pcm_expect_nonfinite_detailed_scan_f32(&samples32, 2).unwrap();
    assert_detailed_scan_matches_oracle(&details32, &expected32);

    // A consumer artifact can be built from upstream frame/channel/kind
    // locations without reimplementing IEEE classification or planar indexing.
    let consumer_affected_positions: Vec<(usize, usize)> = details32
        .locations
        .iter()
        .map(|sample| (sample.frame, sample.channel))
        .collect();
    assert_eq!(
        consumer_affected_positions,
        [(0, 1), (1, 0), (3, 0), (3, 1)]
    );

    let samples64 = [f64::from_bits(1), f64::NAN, -0.0, f64::NEG_INFINITY];
    let details64 = scan_planar_f64_detailed(&samples64, 2).unwrap();
    let expected64 = pcm_expect_nonfinite_detailed_scan_f64(&samples64, 2).unwrap();
    assert_detailed_scan_matches_oracle(&details64, &expected64);
}

#[test]
fn dsp_nan_propagates_and_history_affects_next_block_matching_oracle() {
    let taps = [1.0, 2.0];
    let first_input = [0.0, 0.0, 0.0, f32::NAN];
    let second_input = [0.0, 0.0, 0.0, 0.0];
    let mut boundary =
        NonFiniteStageBoundary::prepare(NonFinitePolicy::Propagate, 0.0, 1, 4).unwrap();
    let mut filter = FirFilter::prepare(&taps, 4).unwrap();
    let mut oracle_history = vec![0.0; taps.len() - 1];

    let expected_input =
        pcm_expect_nonfinite_input(&first_input, 1, NonFinitePolicy::Propagate, 0.0).unwrap();
    let inspected = boundary.inspect(&first_input).unwrap();
    assert_scan_matches_oracle(inspected.scan, expected_input.scan);
    let oracle_samples = expected_input.samples.unwrap();
    assert_eq!(inspected.samples.len(), oracle_samples.len());
    for (&got, &want) in inspected.samples.iter().zip(&oracle_samples) {
        assert_eq!(got.to_bits(), want.to_bits());
    }

    let mut first_output = [0.0; 4];
    filter
        .process(&mut first_output, inspected.samples)
        .unwrap();
    let (expected_output, next_history) =
        pcm_reference_fir_block(&taps, &oracle_history, &oracle_samples).unwrap();
    pcm_assert_f32_value_classes(&first_output, &expected_output).unwrap();
    oracle_history = next_history;
    assert!(first_output[3].is_nan());

    let inspected = boundary.inspect(&second_input).unwrap();
    let mut second_output = [0.0; 4];
    filter
        .process(&mut second_output, inspected.samples)
        .unwrap();
    let (expected_output, _) =
        pcm_reference_fir_block(&taps, &oracle_history, &second_input).unwrap();
    pcm_assert_f32_value_classes(&second_output, &expected_output).unwrap();
    assert!(
        second_output[0].is_nan(),
        "NaN carried in FIR history must affect the next block"
    );
}

#[test]
fn dsp_infinities_reject_block_and_preserve_fir_history_matching_oracle() {
    let taps = [1.0, 2.0];
    let rejected_input = [1.0, f32::INFINITY, 2.0, f32::NEG_INFINITY];
    let next_input = [1.0, 0.0, 0.0, 0.0];
    let mut boundary = NonFiniteStageBoundary::prepare(NonFinitePolicy::Reject, 0.0, 1, 4).unwrap();
    let mut filter = FirFilter::prepare(&taps, 4).unwrap();

    let expected_input =
        pcm_expect_nonfinite_input(&rejected_input, 1, NonFinitePolicy::Reject, 0.0).unwrap();
    assert!(expected_input.samples.is_none());
    let Err(NonFiniteApplyError::Rejected { scan }) = boundary.inspect(&rejected_input) else {
        panic!("non-finite block must be rejected");
    };
    assert_scan_matches_oracle(scan, expected_input.scan);

    // No output is published for the rejected call. The next accepted block
    // must therefore use the same all-zero history as a fresh FIR stream.
    let inspected = boundary.inspect(&next_input).unwrap();
    let mut output = [0.0; 4];
    filter.process(&mut output, inspected.samples).unwrap();
    let (expected_output, _) = pcm_reference_fir_block(&taps, &[0.0], &next_input).unwrap();
    pcm_assert_f32_value_classes(&output, &expected_output).unwrap();
    assert_eq!(output, [1.0, 2.0, 0.0, 0.0]);
}

#[test]
fn dsp_replace_uses_finite_substitute_for_output_and_history_matching_oracle() {
    let taps = [1.0, 2.0];
    let first_input = [0.0, f32::NAN, 0.0, f32::INFINITY];
    let second_input = [0.0, 0.0, 0.0, 0.0];
    let mut boundary =
        NonFiniteStageBoundary::prepare(NonFinitePolicy::Replace, 0.0, 1, 4).unwrap();
    let mut filter = FirFilter::prepare(&taps, 4).unwrap();

    let expected_input =
        pcm_expect_nonfinite_input(&first_input, 1, NonFinitePolicy::Replace, 0.0).unwrap();
    let inspected = boundary.inspect(&first_input).unwrap();
    assert!(inspected.replaced);
    assert_scan_matches_oracle(inspected.scan, expected_input.scan);
    let oracle_samples = expected_input.samples.unwrap();
    assert_eq!(inspected.samples, oracle_samples.as_slice());
    assert!(inspected.samples.iter().all(|s| s.is_finite()));

    let mut first_output = [0.0; 4];
    filter
        .process(&mut first_output, inspected.samples)
        .unwrap();
    let (expected_output, oracle_history) =
        pcm_reference_fir_block(&taps, &[0.0], &oracle_samples).unwrap();
    pcm_assert_f32_value_classes(&first_output, &expected_output).unwrap();

    let inspected = boundary.inspect(&second_input).unwrap();
    let mut second_output = [0.0; 4];
    filter
        .process(&mut second_output, inspected.samples)
        .unwrap();
    let (expected_output, _) =
        pcm_reference_fir_block(&taps, &oracle_history, &second_input).unwrap();
    pcm_assert_f32_value_classes(&second_output, &expected_output).unwrap();
    assert_eq!(second_output, [0.0; 4]);
}

fn nonfinite_output_pattern(frames: usize) -> Arc<Vec<f32>> {
    let mut samples = vec![0.25; frames * 2];
    samples[2] = f32::INFINITY;
    samples[3] = f32::NEG_INFINITY;
    samples[frames + 1] = f32::NAN;
    Arc::new(samples)
}

fn copying_graph(samples: Arc<Vec<f32>>) -> Graph {
    let mut graph = Graph::new();
    graph.push(Box::new(
        move |out: &mut AudioBufferViewMut<'_, f32>, _ctx: &RtContext| {
            out.data_mut().copy_from_slice(&samples);
        },
    ));
    graph
}

#[test]
fn device_boundary_zero_replace_matches_oracle_frames_position_and_notifications() {
    let mut backend = ScriptedBackend::new(test_clock());
    let handle = backend
        .add_device(output_only_spec("nonfinite-out"))
        .unwrap();
    let frames = 256;
    let pattern = nonfinite_output_pattern(frames);
    let config = SessionNonFiniteConfig {
        policy: NonFinitePolicy::Replace,
        replacement: 0.0,
        notification_capacity: 2,
    };
    let mut pipeline = PlaybackPipeline::open_with_non_finite_policy(
        &handle,
        out_config(),
        copying_graph(Arc::clone(&pattern)),
        config,
    )
    .unwrap();

    let reports = pipeline.pump_blocks(2).unwrap();
    assert_eq!(reports[0].frames, 256);
    assert_eq!(reports[0].position, 0);
    assert_eq!(reports[1].frames, 256);
    assert_eq!(reports[1].position, 256);

    let expected =
        pcm_expect_nonfinite_device_output(&pattern, 2, NonFinitePolicy::Replace, 0.0).unwrap();
    let captured = pipeline.captured();
    assert_eq!(captured.len(), 2);
    for (index, block) in captured.iter().enumerate() {
        assert_eq!(block.start_frame, index as u64 * 256);
        assert_eq!(block.frames, 256);
        assert_eq!(block.channels, 2);
        pcm_assert_f32_value_classes(&block.data, &expected).unwrap();
        assert_eq!(block.data[2].to_bits(), 0.0f32.to_bits());
        assert_eq!(block.data[3].to_bits(), 0.0f32.to_bits());
        assert_eq!(block.data[257].to_bits(), 0.0f32.to_bits());
        assert_eq!(block.data[0], 0.25);
        assert_eq!(block.data[256], 0.25);
    }

    // Mutation sensitivity: turning a substituted position back into a
    // non-zero finite value must make the independent comparison fail.
    let mut mutated = captured[0].data.clone();
    mutated[2] = 1.0;
    assert!(pcm_assert_f32_value_classes(&mutated, &expected).is_err());

    let events = pipeline.session().drain_non_finite_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].first_frame, 0);
    assert_eq!(events[1].first_frame, 256);
    for event in events {
        assert_eq!(event.frames, 256);
        assert_eq!(event.channels, 2);
        assert_eq!(event.affected_samples, 3);
    }
    let stats = pipeline.session().non_finite_stats();
    assert_eq!(stats.affected_blocks, 2);
    assert_eq!(stats.affected_samples, 6);
    assert_eq!(stats.dropped_notifications, 0);
    pipeline.stop().unwrap();
}
