// Independent, synchronous ABI control replay; no lookahead, sleep, async
// host output, state attestation or simulated plug-in. This is not a claim
// about a plug-in's native offline mode or PreparedRender support.
#[test]
fn offline_wire_replay_matches_two_independent_ramps() {
    use ruviform_audio_plugin_bridge::replay_control_chunks_offline;
    use ruviform_media_core::{MediaTime, PlanGeneration, TimeBase};
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlChunkPlan, ControlInterpolation, ControlRateDomain, ControlShape,
        ControlStreamSegment,
    };

    let base = TimeBase::sample_rate(48_000).unwrap();
    let generation = PlanGeneration::new(1);
    let ramp = |id, first, last| ControlStreamSegment {
        target: ParamId(id),
        start: MediaTime::new(0, base),
        end: MediaTime::new(2048, base),
        domain: ControlRateDomain::TransportFrame,
        plan_generation: generation,
        shape: ControlShape {
            start_value: ParamValue::new(first).unwrap(),
            end_value: ParamValue::new(last).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        },
    };
    for stride in [1_u32, 8] {
        let plan = ControlChunkPlan::new(
            base,
            ControlChunkGrid::new(stride).unwrap(),
            vec![ramp(0, 0.125, 0.125 + 1.0 / 4096.0), ramp(1, 0.25, 0.0)],
        )
        .unwrap();
        // Two fresh instances, seek both ways and repeat. A stale held
        // value on a non-grid start must not leak from the preceding block.
        for _ in 0..2 {
            let mut plugin = prepared_plugin_at(DYNAMIC_INDEX);
            for tick in [3_u16, 67, 131, 1984, 16, 3] {
                let events = replay_control_chunks_offline(
                    &plan,
                    MediaTime::new(i64::from(tick), base),
                    FRAMES_U32,
                    generation,
                )
                .unwrap();
                let (result, channels) = drive_block(&mut *plugin, &events);
                assert!(matches!(
                    result.status,
                    ruviform_plugin_core::ProcessStatus::Continue
                ));
                for (channel, amplitude) in channels.iter().zip([0.5_f32, -0.25]) {
                    for (offset, sample) in channel.iter().enumerate() {
                        let frame = u32::from(tick) + u32::try_from(offset).unwrap();
                        let t = f32::from(u16::try_from(frame / stride * stride).unwrap());
                        // Layout A gain=p0 + 2*p1; both ramp coefficients
                        // are exact powers of two and cannot mask a skew.
                        let expected = amplitude * (0.625 + t / 8_388_608.0 - t / 4096.0);
                        assert_eq!(
                            sample.to_bits(),
                            expected.to_bits(),
                            "stride={stride} frame={frame}"
                        );
                    }
                }
            }
        }
    }
}
