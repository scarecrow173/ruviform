// Included by both test_gain runner integration suites. Exercise the actual
// source → PluginNode → IPC → fixture ABI → PCM path, never an event echo.
fn install_gain_chunks(rig: &mut AttachRig, stride: u32, linear: bool) {
    use ruviform_media_core::{MediaDuration, MediaRange};
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlChunkPlan, ControlInterpolation, ControlRateDomain, ControlShape,
        ControlStreamSegment, ParamEvent, ParamId, ParamValue,
    };

    let base = frame_base();
    let generation = PlanGeneration::new(1);
    let mut plan = TransportPlanBuilder::<EventKind>::new(base, generation)
        .with_tempo_map(tempo_map_150bpm(), TempoMapRevision::new(1));
    // A colliding authored value must lose to the chunk update at the same offset.
    plan.event(
        MediaTime::new(80, base),
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.0).unwrap(),
        }),
    )
    .unwrap();
    rig.control.install_plan(Arc::new(plan.build()), 0).unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    let segment = |start, end, first, last, interpolation| ControlStreamSegment {
        target: ParamId(0),
        start: MediaTime::new(start, base),
        end: MediaTime::new(end, base),
        domain: ControlRateDomain::TransportFrame,
        plan_generation: generation,
        shape: ControlShape {
            start_value: ParamValue::new(first).unwrap(),
            end_value: ParamValue::new(last).unwrap(),
            interpolation,
            quantization: None,
        },
    };
    let segments = if linear {
        rig.control
            .request(TransportCommand::Seek(MediaTime::new(13, base)), 0)
            .unwrap();
        vec![segment(0, 4096, 0.25, 0.5, ControlInterpolation::Linear)]
    } else {
        rig.control
            .request(
                TransportCommand::SetLoop(MediaRange::new(
                    MediaTime::new(0, base),
                    MediaDuration::new(192, base),
                )),
                0,
            )
            .unwrap();
        vec![
            segment(0, 80, 0.25, 0.25, ControlInterpolation::Step),
            segment(80, 512, 0.5, 0.5, ControlInterpolation::Step),
        ]
    };
    let chunks =
        ControlChunkPlan::new(base, ControlChunkGrid::new(stride).unwrap(), segments).unwrap();
    rig.control.install_chunk_plan(Arc::new(chunks)).unwrap();
}

fn chunk_pcm_case(stride: u32, linear: bool, frames: u32) {
    use ruviform_plugin_core::ProcessConfig;
    const CALLS: u32 = 8;
    let n = usize::try_from(frames).unwrap();
    let min = if linear { 1 } else { 64 };
    let (host, handle) = fixture_host(frames, min, gain_descriptor());
    let mut cfg = attach_config();
    cfg.bounds.max_frames = frames;
    cfg.process_config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), min, frames).unwrap();
    let mut rig = build_attached_rig(host, handle, &cfg);
    install_gain_chunks(&mut rig, stride, linear);
    let lookahead = u32::try_from(L1_LOOKAHEAD).unwrap();
    assert_eq!(rig.host.latency_frames(handle), Some(frames * lookahead));
    let mut compared = 0;
    let mut worst = std::time::Duration::ZERO;
    for call in 0..CALLS {
        // Distinct tags detect skipped/repeated blocks even under constant gain.
        let tag = 0.5 + f32::from(u16::try_from(call).unwrap()) / 64.0;
        {
            let mut slot = rig.rt.input_writer(rig.src_out, n).unwrap();
            for (ch, v) in [tag, -tag].into_iter().enumerate() {
                slot.data.channel_mut(ch).unwrap()[..n].fill(v);
            }
        }
        // Pace outside the callback. Do not count missing or passthrough PCM as evidence.
        std::thread::sleep(std::time::Duration::from_millis(25));
        let start = std::time::Instant::now();
        rig.rt.process(n, &RtContext::mint()).unwrap();
        worst = worst.max(start.elapsed());
        let counters = rig.host.audio_counters(handle).unwrap();
        assert_eq!(counters.dropped_submits, 0, "drop at {call}");
        assert_eq!(
            counters.passthrough_submits,
            u64::from((call + 1).min(lookahead)),
            "only startup passthrough is legal at {call}"
        );
        let Some(source) = call.checked_sub(lookahead) else {
            continue;
        };
        let pcm = drain_sink(&mut rig.rt, rig.sink_in);
        let amplitude = 0.5 + f32::from(u16::try_from(source).unwrap()) / 64.0;
        assert_eq!(pcm.len(), 2);
        for offset in 0..frames {
            let frame = source * frames + offset;
            let gain = if linear {
                let grid = (13 + frame) / stride * stride;
                0.5 + f32::from(u16::try_from(grid).unwrap()) / 8192.0
            } else if frame % 192 < 80 {
                0.5
            } else {
                1.0
            };
            for (ch, v) in [amplitude, -amplitude].into_iter().enumerate() {
                let actual = pcm[ch][usize::try_from(offset).unwrap()];
                let expected = v * gain;
                assert!(
                    (actual - expected).abs() < 1e-6,
                    "stride={stride} linear={linear} call={call} frame={frame} ch={ch} actual={actual} expected={expected}"
                );
                compared += 1;
            }
        }
    }
    assert_liveness(&rig);
    let snapshot = rig.control.snapshot();
    assert_eq!(snapshot.chunk_calls_rejected, 0);
    assert_eq!(snapshot.chunk_values_skipped, 0);
    assert_eq!(snapshot.chunk_capacity_dropped_segments, 0);
    check_measured_scope(stride, frames, linear);
    assert_eq!(compared, (CALLS - lookahead) * frames * 2);
    eprintln!(
        "gain: frames={frames} stride={stride} linear={linear} verified={compared} pipeline={} peak_callback={worst:?}",
        frames * lookahead
    );
}

#[test]
#[ignore = "requires the workspace test_gain cdylib and l1-runner"]
fn attach_real_gain_chunk_pcm_matches_absolute_grid() {
    assert_fixture_present();
    for stride in [1, 8] {
        for linear in [false, true] {
            chunk_pcm_case(stride, linear, 64);
        }
    }
    chunk_pcm_case(1, true, 254);
    chunk_pcm_case(1, true, 255);
    chunk_pcm_case(1, true, 512);
}

// Test-local projection only: never publish these numbers on the general
// backend. One gain stream, this rate/block geometry and this exact artifact.
fn check_measured_scope(stride: u32, frames: u32, linear: bool) {
    use ruviform_audio_plugin_bridge::{
        CapabilityLevel, ControlDegradationPolicy, ControlDeliveryCapability,
        ControlDeliveryRejection, ControlDeliveryRequest, ControlDeliveryVerdict,
        ControlResourceBudget, DomainSupport, RateBudget, certify_chunk_delivery,
        check_param_write_delivery, control_delivery_capability_for, evaluate_control_delivery,
    };
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlDeliveryClass, ControlInterpolation, ControlRateDomain,
        ParamFlags, ParamId, ParamInfo, ParamWriteMeans,
    };
    let grid = ControlChunkGrid::new(stride).unwrap();
    let domain = ControlRateDomain::TransportFrame;
    let rate = RateBudget {
        domain,
        updates_per_second: 48_000 / u64::from(stride),
    };
    let class = if stride == 1 {
        ControlDeliveryClass::AudioRateStream
    } else {
        ControlDeliveryClass::FrameAccurateEvent
    };
    let budget = ControlResourceBudget {
        max_streams_per_block: 1,
        // Grid plus held priming and the interfering authored write.
        max_values_per_block: frames / stride + 2,
    };
    let cap = ControlDeliveryCapability {
        precision: class,
        supported_domains: DomainSupport::single(domain),
        max_rate: Some(rate),
        frame_base: Some(frame_base()),
        latency_frames: Some(u64::from(frames) * L1_LOOKAHEAD),
        resource_budget: budget,
        frame_accurate_events: CapabilityLevel::Verified,
        audio_rate_delivery: if stride == 1 {
            CapabilityLevel::Verified
        } else {
            CapabilityLevel::Unknown
        },
    };
    let mut request = ControlDeliveryRequest {
        required_class: class,
        required_domain: domain,
        required_interpolation: if linear {
            ControlInterpolation::Linear
        } else {
            ControlInterpolation::Step
        },
        required_rate: Some(rate),
        max_latency_frames: cap.latency_frames,
        budget,
        on_degrade: ControlDegradationPolicy::FailStop,
    };
    let gain = ParamInfo {
        id: ParamId(0),
        name: "Gain",
        unit: "",
        min_value: 0.0,
        max_value: 2.0,
        default_value: 1.0,
        flags: ParamFlags::AUTOMATABLE,
    };
    assert_eq!(
        evaluate_control_delivery(&cap, &request),
        ControlDeliveryVerdict::Accepted
    );
    assert_eq!(certify_chunk_delivery(&cap, grid).claimable_class, class);
    assert_eq!(
        check_param_write_delivery(&cap, &gain, ParamWriteMeans::AudioRateStream).is_ok(),
        stride == 1
    );
    let general = control_delivery_capability_for(gain_backend());
    assert!(check_param_write_delivery(&general, &gain, ParamWriteMeans::AudioRateStream).is_err());
    assert_ne!(
        certify_chunk_delivery(&general, grid).claimable_class,
        ControlDeliveryClass::AudioRateStream
    );
    request.budget.max_values_per_block += 1;
    assert_eq!(
        evaluate_control_delivery(&cap, &request),
        ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::BudgetExceeded)
    );
    request.budget = budget;
    request.required_class = ControlDeliveryClass::AudioRateStream;
    request.required_domain = ControlRateDomain::AudioSample;
    assert!(matches!(
        evaluate_control_delivery(&cap, &request),
        ControlDeliveryVerdict::Rejected(_)
    ));
}
