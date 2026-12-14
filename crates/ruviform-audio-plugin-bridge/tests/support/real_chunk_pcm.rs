// Included by both test_gain runner integration suites. Exercise the actual
// source → PluginNode → IPC → fixture ABI → PCM path, never an event echo.
#[global_allocator]
static COUNTER_ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn install_gain_chunks(rig: &mut AttachRig, stride: u32, linear: bool, with_midi: bool) {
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
    if with_midi {
        plan.event(MediaTime::new(90, base), 0, EventKind::Midi(note_on(64)))
            .unwrap();
    }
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
    install_gain_chunks(&mut rig, stride, linear, false);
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
        assert_no_alloc::assert_no_alloc(|| rig.rt.process(n, &RtContext::mint())).unwrap();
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
    check_measured_scope(stride, frames, linear, 1);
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
// backend. Only these targets, rate/block geometry and exact fixture.
fn check_measured_scope(stride: u32, frames: u32, linear: bool, streams: u32) {
    use ruviform_audio_plugin_bridge::{
        CapabilityLevel, ControlDegradationPolicy, ControlDeliveryCapability,
        ControlDeliveryRejection, ControlDeliveryRequest, ControlDeliveryVerdict,
        ControlResourceBudget, DomainSupport, RateBudget, certify_chunk_delivery,
        evaluate_control_delivery,
    };
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlDeliveryClass, ControlInterpolation, ControlRateDomain,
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
        max_streams_per_block: streams,
        // Grid plus one priming value and one authored write for test_gain;
        // two priming values and no authored write for layout A.
        max_values_per_block: streams * (frames / stride) + 2,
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
    assert_eq!(
        evaluate_control_delivery(&cap, &request),
        ControlDeliveryVerdict::Accepted
    );
    assert_eq!(certify_chunk_delivery(&cap, grid).claimable_class, class);
    check_fixture_params(&cap, grid, streams, stride);
    request.budget.max_streams_per_block += 1;
    assert_eq!(
        evaluate_control_delivery(&cap, &request),
        ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::BudgetExceeded)
    );
    request.budget = budget;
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

// Do not certify from the sender's count. Equal-offset priming and authored
// controls can disappear without any audible change; ask the fixture instead.
#[test]
#[ignore = "requires the workspace test_gain cdylib and l1-runner"]
fn attach_real_gain_chunk_density_before_and_after_wire_limit() {
    const FLAG: &str = "RUVIFORM_RF1334_COUNTS";
    if std::env::var_os(FLAG).is_none() {
        // Avoid mutating the test process's environment or other L1 children.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "attach_integration::attach_real_gain_chunk_density_before_and_after_wire_limit",
                "--ignored",
                "--nocapture",
            ])
            .env(FLAG, "1")
            .output()
            .unwrap();
        let trace = String::from_utf8_lossy(&output.stderr);
        eprint!("{trace}");
        assert!(output.status.success() && trace.contains("density matrix complete"));
        return;
    }
    assert_fixture_present();
    for merged in [255, 256, 257, 1023, 1024, 1025] {
        gain_density(merged, false);
        gain_density(merged, true);
    }
    eprintln!("density matrix complete");
}

fn gain_density(merged: u32, with_midi: bool) {
    use ruviform_plugin_core::ProcessConfig;

    // TransportFrame 48 kHz, stride 1, seek to 13: one held priming
    // value, one authored value at 80, and one grid value per frame.
    // The optional MIDI coevent occupies a wire slot. This fixture decodes
    // only gain, so its marker cannot be used as evidence of MIDI delivery.
    let frames = merged - 2 - u32::from(with_midi);
    let n = usize::try_from(frames).unwrap();
    let (host, handle) = fixture_host(frames, 1, gain_descriptor());
    let mut cfg = attach_config();
    cfg.bounds.max_frames = frames;
    cfg.process_config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, frames).unwrap();
    let mut rig = build_attached_rig(host, handle, &cfg);
    install_gain_chunks(&mut rig, 1, true, with_midi);
    let lookahead = u32::try_from(L1_LOOKAHEAD).unwrap();
    assert_eq!(rig.host.latency_frames(handle), Some(frames * lookahead));
    let mut peak = std::time::Duration::ZERO;
    for call in 0..lookahead + 2 {
        let tag = 0.5 + f32::from(u16::try_from(call).unwrap()) / 64.0;
        {
            let mut slot = rig.rt.input_writer(rig.src_out, n).unwrap();
            slot.data.channel_mut(0).unwrap()[..n].fill(tag);
            slot.data.channel_mut(1).unwrap()[..n].fill(-tag);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        let start = std::time::Instant::now();
        assert_no_alloc::assert_no_alloc(|| rig.rt.process(n, &RtContext::mint())).unwrap();
        peak = peak.max(start.elapsed());
        let snapshot = rig.control.snapshot();
        let counters = rig.host.audio_counters(handle).unwrap();
        assert_eq!(snapshot.chunk_calls_rejected, 0);
        assert_eq!(snapshot.chunk_values_skipped, 0);
        assert_eq!(snapshot.chunk_capacity_dropped_segments, 0);
        assert_eq!(counters.dropped_submits, 0);
        assert_liveness(&rig);
        if merged == 1025 {
            // Over the L1 event ceiling: rejected before even the first
            // lookahead submit. No child ABI result is claimed here.
            assert_eq!(snapshot.endpoint_errors, 1);
            assert_eq!(counters.passthrough_submits, 0);
            assert!(is_silent(&drain_sink(&mut rig.rt, rig.sink_in)));
            eprintln!("density={merged} midi={with_midi} endpoint_rejected=1 abi=not_run");
            return;
        }
        assert_eq!(snapshot.endpoint_errors, 0);
        assert_eq!(
            counters.passthrough_submits,
            u64::from((call + 1).min(lookahead))
        );
        let Some(source) = call.checked_sub(lookahead) else {
            continue;
        };
        let pcm = drain_sink(&mut rig.rt, rig.sink_in);
        let count = frames + 1 + u32::from(source == 0);
        let observed = pcm[1][0] * 2048.0;
        assert_eq!(
            observed.to_bits(),
            f32::from(u16::try_from(count).unwrap()).to_bits(),
            "source={source} observed={observed} expected={count}"
        );
        let amplitude = 0.5 + f32::from(u16::try_from(source).unwrap()) / 64.0;
        for offset in 0..frames {
            let absolute = 13 + source * frames + offset;
            let expected = amplitude * (0.5 + f32::from(u16::try_from(absolute).unwrap()) / 8192.0);
            let i = usize::try_from(offset).unwrap();
            assert!((pcm[0][i] - expected).abs() < 1e-6, "frame {absolute}");
            if i != 0 {
                assert!((pcm[1][i] + expected).abs() < 1e-6, "frame {absolute}");
            }
        }
        eprintln!(
            "density={merged} midi={with_midi} source={source} abi_events={observed} peak_callback={peak:?}"
        );
    }
}

// RF#1334: test_gain deliberately has only one writable ID. Use layout A of
// test_dynamic_params for two independent targets in ONE process call.
fn dual_stream_rig(frames: u32, extra: bool) -> (AttachRig, usize, usize) {
    use ruviform_audio_plugin_bridge::{CHUNK_MAX_EVENTS_PER_CALL, CHUNK_PLAN_MAX_SEGMENTS};
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlChunkPlan, ControlInterpolation, ControlRateDomain, ControlShape,
        ControlStreamSegment, Event, ParamEvent, ParamId, ParamValue, ResolvedControlSegment,
    };

    assert_fixture_present();
    let (host, handle) = fixture_host(frames, 1, dynamic_descriptor());
    let mut rig = build_attached_rig(host, handle, &frame_indexed_attach_config(frames));
    let base = frame_base();
    let generation = PlanGeneration::new(1);
    let mut plan = TransportPlanBuilder::<EventKind>::new(base, generation);
    if extra {
        // A single extra authored event must reject the entire first block.
        plan.event(
            MediaTime::new(37, base),
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(1),
                value: ParamValue::new(0.0).unwrap(),
            }),
        )
        .unwrap();
    }
    rig.control.install_plan(Arc::new(plan.build()), 0).unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    rig.control
        .request(TransportCommand::Seek(MediaTime::new(3, base)), 0)
        .unwrap();

    let ramp = |target, first, last| ControlStreamSegment {
        target: ParamId(target),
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
    let chunks = ControlChunkPlan::new(
        base,
        ControlChunkGrid::new(1).unwrap(),
        vec![ramp(0, 0.125, 0.125 + 1.0 / 4096.0), ramp(1, 0.25, 0.0)],
    )
    .unwrap();
    let scratch = chunks.call_scratch_bounds(frames);
    // Payload of the three PluginNode chunk scratch arrays, not total RSS.
    let payload = |slots, events| {
        slots * size_of::<ResolvedControlSegment>() + (slots + events) * size_of::<Event>()
    };
    let required = payload(scratch.resolved, scratch.chunks);
    let reserved = payload(CHUNK_PLAN_MAX_SEGMENTS, CHUNK_MAX_EVENTS_PER_CALL);
    assert_eq!(scratch.resolved, scratch.priming);
    assert!(required <= reserved);
    rig.control.install_chunk_plan(Arc::new(chunks)).unwrap();

    (rig, required, reserved)
}

fn dual_stream_case(frames: u32, extra: bool) {
    let (mut rig, required, reserved) = dual_stream_rig(frames, extra);
    let handle = rig.handle;
    let n = usize::try_from(frames).unwrap();
    let merged = 2 * (frames + 1) + u32::from(extra); // two held values after seek
    let lag = u32::try_from(L1_LOOKAHEAD).unwrap();
    assert_eq!(rig.host.latency_frames(handle), Some(frames * lag));
    let mut peak = std::time::Duration::ZERO;
    let mut checked = 0;
    let tags = [0.5, 0.25, 0.125, 0.0625];
    for (call, tag) in tags.into_iter().enumerate() {
        {
            let mut input = rig.rt.input_writer(rig.src_out, n).unwrap();
            input.data.channel_mut(0).unwrap()[..n].fill(tag);
            input.data.channel_mut(1).unwrap()[..n].fill(-tag);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        let start = std::time::Instant::now();
        assert_no_alloc::assert_no_alloc(|| rig.rt.process(n, &RtContext::mint())).unwrap();
        peak = peak.max(start.elapsed());
        assert_liveness(&rig);
        let snapshot = rig.control.snapshot();
        let counters = rig.host.audio_counters(handle).unwrap();
        assert_eq!(snapshot.chunk_calls, u64::try_from(call + 1).unwrap());
        assert_eq!(snapshot.chunk_calls_rejected, 0);
        assert_eq!(snapshot.chunk_capacity_dropped_segments, 0);
        assert_eq!(snapshot.chunk_values_skipped, 0);
        assert_eq!(snapshot.event_merge_truncated, 0);
        assert_eq!(counters.dropped_submits, 0);
        assert_eq!(counters.results_failed_observed, 0);
        assert_eq!(counters.results_dropped, 0);
        if merged == 1025 {
            assert_eq!(snapshot.endpoint_errors, 1);
            assert_eq!(counters.passthrough_submits, 0);
            assert!(is_silent(&drain_sink(&mut rig.rt, rig.sink_in)));
            eprintln!("dual merged=1025 endpoint_rejected=1 abi=not_run peak_callback={peak:?}");
            return;
        }
        assert_eq!(snapshot.endpoint_errors, 0);
        let call = u32::try_from(call).unwrap();
        assert_eq!(counters.passthrough_submits, u64::from((call + 1).min(lag)));
        let Some(source) = call.checked_sub(lag) else {
            continue;
        };
        let pcm = drain_sink(&mut rig.rt, rig.sink_in);
        let amplitude = tags[usize::try_from(source).unwrap()];
        // Layout A gain = p0 + 2*p1. In units of 2^-23 the two offsets
        // contribute +t0 and -2048*t1. No two (t0,t1) in [0,2048)^2
        // alias; powers-of-two input tags preserve even p0's low bits.
        for offset in 0..frames {
            let tick = 3 + source * frames + offset;
            let t = f32::from(u16::try_from(tick).unwrap());
            let expected = amplitude * (0.625 + t / 8_388_608.0 - t / 4096.0);
            let i = usize::try_from(offset).unwrap();
            for (ch, sample) in [expected, -expected].into_iter().enumerate() {
                assert_eq!(
                    pcm[ch][i].to_bits(),
                    sample.to_bits(),
                    "tick={tick} ch={ch}"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 4 * frames);
    check_measured_scope(1, frames, true, 2);
    eprintln!(
        "dual frames={frames} merged={merged} pcm={checked} lag={} peak_callback={peak:?} scratch_bytes={required}/{reserved}",
        lag * frames
    );
}

#[test]
#[ignore = "requires test_dynamic_params and the real L1 runner"]
fn attach_dual_stream_pcm_64() {
    dual_stream_case(64, false);
}

#[test]
#[ignore = "requires test_dynamic_params and the real L1 runner"]
fn attach_dual_stream_pcm_1024_wire_slots() {
    dual_stream_case(511, false);
}

#[test]
#[ignore = "requires test_dynamic_params and the real L1 runner"]
fn attach_dual_stream_rejects_1025_wire_slots() {
    dual_stream_case(511, true);
}

fn check_fixture_params(
    cap: &ruviform_audio_plugin_bridge::ControlDeliveryCapability,
    grid: ruviform_plugin_core::ControlChunkGrid,
    streams: u32,
    stride: u32,
) {
    use ruviform_audio_plugin_bridge::{
        certify_chunk_delivery, check_param_write_delivery, control_delivery_capability_for,
    };
    use ruviform_plugin_core::{
        ControlDeliveryClass, ParamFlags, ParamId, ParamInfo, ParamWriteMeans,
    };
    let gain = ParamInfo {
        id: ParamId(0),
        name: "Gain",
        unit: "",
        min_value: 0.0,
        max_value: if streams == 1 { 2.0 } else { 1.0 },
        default_value: 1.0,
        flags: ParamFlags::AUTOMATABLE,
    };
    assert_eq!(
        check_param_write_delivery(cap, &gain, ParamWriteMeans::AudioRateStream).is_ok(),
        stride == 1
    );
    if streams == 2 {
        let second = ParamInfo {
            id: ParamId(1),
            name: "Removable",
            default_value: 0.0,
            ..gain
        };
        assert!(check_param_write_delivery(cap, &second, ParamWriteMeans::AudioRateStream).is_ok());
    }
    let general = control_delivery_capability_for(gain_backend());
    assert!(check_param_write_delivery(&general, &gain, ParamWriteMeans::AudioRateStream).is_err());
    assert_ne!(
        certify_chunk_delivery(&general, grid).claimable_class,
        ControlDeliveryClass::AudioRateStream
    );
}
