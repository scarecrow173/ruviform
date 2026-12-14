// Included by both test_gain runner integration suites. Exercise the actual
// source → PluginNode → IPC → fixture ABI → PCM path, never an event echo.
#[cfg(debug_assertions)]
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
fn fixture_capability(
    stride: u32,
    frames: u32,
    streams: u32,
) -> ruviform_audio_plugin_bridge::ControlDeliveryCapability {
    use ruviform_audio_plugin_bridge::{
        CapabilityLevel, ControlDeliveryCapability, ControlResourceBudget, DomainSupport,
        RateBudget,
    };
    use ruviform_plugin_core::{ControlDeliveryClass, ControlRateDomain};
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
    ControlDeliveryCapability {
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
    }
}

fn check_measured_scope(stride: u32, frames: u32, linear: bool, streams: u32) {
    use ruviform_audio_plugin_bridge::{
        ControlDegradationPolicy, ControlDeliveryRejection, ControlDeliveryRequest,
        ControlDeliveryVerdict, certify_chunk_delivery, evaluate_control_delivery,
    };
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlDeliveryClass, ControlInterpolation, ControlRateDomain,
    };
    let grid = ControlChunkGrid::new(stride).unwrap();
    let cap = fixture_capability(stride, frames, streams);
    let budget = cap.resource_budget;
    let rate = cap.max_rate.unwrap();
    let class = cap.precision;
    let domain = rate.domain;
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

fn dual_stream_host(frames: u32, lookahead: u64, cfg: &AttachConfig) -> (PluginHost, PluginHandle) {
    let (host, handle) = if lookahead == L1_LOOKAHEAD {
        fixture_host(frames, 1, dynamic_descriptor())
    } else {
        // A different, explicitly budgeted profile, not a change to the
        // default host policy. Keep the same runner, ABI and processing law.
        use ruviform_plugin_host::{HostCommand, OutOfProcessSpec};
        let descriptor = dynamic_descriptor();
        let mut spec = OutOfProcessSpec::new(descriptor, super::runner_program());
        spec.lookahead_blocks = u32::try_from(lookahead).unwrap();
        let mut host = PluginHost::new();
        host.register_out_of_process(spec).unwrap();
        let handle = super::instantiate(&mut host, descriptor.id);
        host.execute(HostCommand::Initialize { handle }).unwrap();
        host.execute(HostCommand::Activate {
            handle,
            config: cfg.process_config,
        })
        .unwrap();
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
        (host, handle)
    };
    assert_eq!(
        host.latency_frames(handle),
        Some(frames * u32::try_from(lookahead).unwrap())
    );
    (host, handle)
}

// RF#1334: test_gain deliberately has only one writable ID. Use layout A of
// test_dynamic_params for two independent targets in ONE process call.
fn dual_stream_rig(frames: u32, extra: bool, lookahead: u64) -> (AttachRig, usize, usize) {
    use ruviform_audio_plugin_bridge::{CHUNK_MAX_EVENTS_PER_CALL, CHUNK_PLAN_MAX_SEGMENTS};
    use ruviform_plugin_core::{
        ControlChunkGrid, ControlChunkPlan, ControlInterpolation, ControlRateDomain, ControlShape,
        ControlStreamSegment, Event, ParamEvent, ParamId, ParamValue, ResolvedControlSegment,
    };

    assert_fixture_present();
    let cfg = frame_indexed_attach_config(frames);
    let (host, handle) = dual_stream_host(frames, lookahead, &cfg);
    let mut rig = build_attached_rig(host, handle, &cfg);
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
    if extra {
        // Keep the direct/legacy negative path: the endpoint itself must
        // still reject an oversized list even if preflight is not used.
        rig.control.install_chunk_plan(Arc::new(chunks)).unwrap();
    } else {
        let mut cap = fixture_capability(1, frames, 2);
        cap.latency_frames = Some(u64::from(frames) * lookahead);
        let budget = rig
            .control
            .install_audio_rate_plan(
                Arc::new(chunks),
                ruviform_audio_plugin_bridge::AudioRateAdmission {
                    mode: ruviform_audio_plugin_bridge::AudioRateMode::WireOnly,
                    capability: &cap,
                    params: &fixture_params(2),
                    generation,
                    max_latency_frames: u64::from(frames) * lookahead,
                    other_events: 0,
                    correlation: ScheduleCorrelationToken::new(318),
                },
            )
            .unwrap();
        assert_eq!(budget, cap.resource_budget);
    }

    (rig, required, reserved)
}

fn dual_stream_case(frames: u32, extra: bool) {
    if !extra && let Ok(mode) = std::env::var("RUVIFORM_RF318_PROBE") {
        assert!(matches!(mode.as_str(), "paced" | "burst" | "buffered"));
        probe_callback_budget(frames, &mode);
    }
    let (mut rig, required, reserved) = dual_stream_rig(frames, extra, L1_LOOKAHEAD);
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
        if call == 0 && !extra {
            let batch = rig.control.drain_reports_with_loss();
            assert_eq!(batch.report_overflows_after, 0);
            assert!(
                batch
                    .reports
                    .iter()
                    .any(|r| matches!(r, NodeReport::AudioRateActivation {
                installed: true, generation, correlation, at,
            } if correlation.get()==318 && *generation == PlanGeneration::new(1) && at.frame()==0))
            );
        }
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
    use ruviform_plugin_core::{ControlDeliveryClass, ParamWriteMeans};
    let [gain, second] = fixture_params(streams);
    assert_eq!(
        check_param_write_delivery(cap, &gain, ParamWriteMeans::AudioRateStream).is_ok(),
        stride == 1
    );
    if streams == 2 {
        assert!(check_param_write_delivery(cap, &second, ParamWriteMeans::AudioRateStream).is_ok());
    }
    let general = control_delivery_capability_for(gain_backend());
    assert!(check_param_write_delivery(&general, &gain, ParamWriteMeans::AudioRateStream).is_err());
    assert_ne!(
        certify_chunk_delivery(&general, grid).claimable_class,
        ControlDeliveryClass::AudioRateStream
    );
}

fn fixture_params(streams: u32) -> [ruviform_plugin_core::ParamInfo; 2] {
    use ruviform_plugin_core::{ParamFlags, ParamId, ParamInfo};
    let gain = ParamInfo {
        id: ParamId(0),
        name: "Gain",
        unit: "",
        min_value: 0.0,
        max_value: if streams == 1 { 2.0 } else { 1.0 },
        default_value: 1.0,
        flags: ParamFlags::AUTOMATABLE,
    };
    let second = ParamInfo {
        id: ParamId(1),
        name: "Removable",
        default_value: 0.0,
        ..gain
    };
    [gain, second]
}

// Optional Linux measurement in a dedicated test process. HWM counts the
// whole process, including unrelated warmup; summing can double-count
// shared mappings. Not a per-plugin reservation or a hard OS limit.
#[cfg(target_os = "linux")]
fn check_peak_residency() -> u64 {
    let peak_kib = |pid: &str| {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    // /proc/thread-self/children requires CONFIG_CHECKPOINT_RESTORE.
    // Scope ps to our direct descendants, then require the runner executable.
    let ids = std::process::Command::new("ps")
        .args(["-o", "pid=", "--ppid", &std::process::id().to_string()])
        .output()
        .unwrap();
    assert!(ids.status.success());
    let runner_exe = std::fs::canonicalize(super::runner_program()).unwrap();
    let ids = String::from_utf8(ids.stdout).unwrap();
    let children: Vec<_> = ids
        .split_whitespace()
        .filter(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| p == runner_exe))
        .collect();
    assert_eq!(
        children.len(),
        1,
        "run this probe with --exact in isolation"
    );
    let host = peak_kib("self");
    let runner = peak_kib(children[0]);
    eprintln!(
        "rf318 peak_kib host={host} runner={runner} combined={}",
        host + runner
    );
    assert!(
        host + runner <= 128 * 1024,
        "fixture residency exceeded 128 MiB"
    );
    (host + runner) * 1024
}

#[cfg(target_os = "linux")]
fn thread_sample() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/thread-self/status").unwrap();
    let switches = status
        .lines()
        .find_map(|s| s.strip_prefix("voluntary_ctxt_switches:"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let cpu = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    (
        switches,
        cpu.split_whitespace().next().unwrap().parse().unwrap(),
    )
}

// No time threshold in the regular lane. Select explicitly in isolation,
// RUVIFORM_RF318_PROBE=paced|buffered|burst. "buffered" changes only
// the declared latency to 8 calls. The Linux burst counter brackets
// the entire callback loop (including input staging), not the child.
// Bursts stress backpressure; dropped submits are NOT delivery evidence.
fn probe_callback_budget(frames: u32, mode: &str) {
    use std::time::{Duration, Instant};
    const CALLS: usize = 128;
    let lookahead = if mode == "buffered" { 8 } else { L1_LOOKAHEAD };
    let (mut rig, _, _) = dual_stream_rig(frames, false, lookahead);
    let n = usize::try_from(frames).unwrap();
    let period = Duration::from_nanos(u64::from(frames) * 1_000_000_000 / 48_000);
    let mut peak = Duration::ZERO;
    let mut late = 0;
    let mut total = Duration::ZERO;
    let mut checked = 0;
    let lag = usize::try_from(lookahead).unwrap();
    let mut mismatches = 0_usize;
    #[cfg(target_os = "linux")]
    let before = thread_sample();
    let tags = [0.5, 0.25, 0.125, 0.0625];
    for call in 0..CALLS {
        if call > 0 {
            rig.control
                .request(TransportCommand::Seek(MediaTime::new(3, frame_base())), 0)
                .unwrap();
        }
        {
            let mut input = rig.rt.input_writer(rig.src_out, n).unwrap();
            let tag = tags[call % tags.len()];
            input.data.channel_mut(0).unwrap()[..n].fill(tag);
            input.data.channel_mut(1).unwrap()[..n].fill(-tag);
        }
        let start = Instant::now();
        assert_no_alloc::assert_no_alloc(|| rig.rt.process(n, &RtContext::mint())).unwrap();
        let elapsed = start.elapsed();
        total += elapsed;
        peak = peak.max(elapsed);
        if elapsed > period {
            late += 1;
        }
        if mode != "burst" {
            if let Some(source) = call.checked_sub(lag) {
                let pcm = drain_sink(&mut rig.rt, rig.sink_in);
                let amplitude = tags[source % tags.len()];
                for (i, (left, right)) in pcm[0].iter().zip(&pcm[1]).take(n).enumerate() {
                    let t = f32::from(u16::try_from(3 + i).unwrap());
                    let expected = amplitude * (0.625 + t / 8_388_608.0 - t / 4096.0);
                    if left.to_bits() != expected.to_bits()
                        || right.to_bits() != (-expected).to_bits()
                    {
                        mismatches += 1;
                    }
                    checked += 2;
                }
            }
            std::thread::sleep(period.saturating_sub(start.elapsed()));
        }
    }
    #[cfg(target_os = "linux")]
    let after = thread_sample();
    let counters = rig.host.audio_counters(rig.handle).unwrap();
    let snapshot = rig.control.snapshot();
    eprintln!(
        "rf318 {mode} bad_frames={mismatches} frames={frames} calls={CALLS} period={period:?} peak={peak:?} total={total:?} late={late} pcm={checked} counters={counters:?}"
    );
    assert_liveness(&rig);
    assert_eq!(snapshot.chunk_calls, u64::try_from(CALLS).unwrap());
    assert_eq!(snapshot.endpoint_errors, 0);
    assert_eq!(snapshot.chunk_calls_rejected, 0);
    assert_eq!(snapshot.chunk_values_skipped, 0);
    assert_eq!(snapshot.event_merge_truncated, 0);
    #[cfg(target_os = "linux")]
    {
        let switches = after.0 - before.0;
        let cpu_ns = after.1 - before.1;
        // schedstat can have coarse accounting; a zero delta is not proof of zero cost.
        eprintln!("rf318 {mode} thread_cpu_ns={cpu_ns} voluntary_switches={switches}");
        let resident = check_peak_residency();
        if mode == "burst" {
            assert_eq!(switches, 0, "voluntary scheduler switch in unpaced burst");
        } else {
            check_observed_profile(frames, lookahead, peak, resident, mismatches, counters);
        }
    }
    if mode != "burst" {
        assert_eq!(checked, (CALLS - lag) * 2 * n);
        assert_eq!(mismatches, 0, "missing, repeated or inexact PCM");
        assert_eq!(counters.dropped_submits, 0);
        assert_eq!(counters.passthrough_submits, lookahead);
        assert_eq!(counters.results_failed_observed, 0);
        assert_eq!(counters.results_dropped, 0);
        assert_eq!(late, 0, "measured callback exceeded block period");
    }
}

#[cfg(target_os = "linux")]
fn check_observed_profile(
    frames: u32,
    lookahead: u64,
    peak: std::time::Duration,
    resident: u64,
    mismatches: usize,
    counters: ruviform_plugin_host::AudioCounterSnapshot,
) {
    let mut cap = fixture_capability(1, frames, 2);
    let latency_frames = u64::from(frames) * lookahead;
    cap.latency_frames = Some(latency_frames);
    let failed = counters.dropped_submits != 0
        || counters.passthrough_submits != lookahead
        || counters.results_failed_observed != 0
        || counters.results_dropped != 0
        || mismatches != 0;
    let observed = ruviform_audio_plugin_bridge::AudioRateObservation {
        sample_rate: 48_000,
        frames,
        latency_frames,
        verified_calls: if failed { 0 } else { 128 - lookahead },
        workload: cap.resource_budget,
        had_failures: failed,
        peak_callback_ns: u64::try_from(peak.as_nanos()).unwrap(),
        peak_resident_bytes: resident,
    };
    observed
        .check(&cap, frames, 128 * 1024 * 1024)
        .expect("unqualified real-time profile");
}
