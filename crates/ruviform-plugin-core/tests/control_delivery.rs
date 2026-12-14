//! rf#318 Event Chunks wire — RT-contract checks for the contract
//! skeleton's materialization path (ADR
//! `issue-318-audio-rate-control-chunk-wire`): resolution and
//! materialization must stay allocation-free inside the measured
//! window (design D6: bounded scratch preallocated at activation,
//! slices only on the hot path).

use ruviform_media_core::{MediaTime, PlanGeneration, TimeBase};
use ruviform_plugin_core::{
    ControlChunkCallScratch, ControlChunkGrid, ControlChunkPlan, ControlDeliveryClass,
    ControlInterpolation, ControlRateDomain, ControlShape, ControlStreamSegment, Event, EventKind,
    MERGE_ORDER_SCRATCH_U16_LEN, ParamEvent, ParamId, ParamQuantization, ParamValue,
    ResolvedControlSegment, materialize_control_chunk_call, materialize_control_chunk_priming,
    materialize_control_chunks, merge_call_events, resolve_control_segments,
};

/// `assert_no_alloc` measurement window — same allocator-disable
/// pattern as `tests/scheduled_control.rs` (Issue #1200).
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const CALL_FRAMES: u32 = 512;
const GRID_STRIDE: u32 = 32;
const STREAMS: usize = 4;

fn frame_base() -> TimeBase {
    TimeBase::sample_rate(48_000).unwrap()
}

fn stream_segments() -> Vec<ControlStreamSegment> {
    (0..STREAMS)
        .map(|index| ControlStreamSegment {
            target: ParamId(u32::try_from(index).unwrap()),
            start: MediaTime::new(0, frame_base()),
            end: MediaTime::new(8_192, frame_base()),
            domain: ControlRateDomain::TransportFrame,
            shape: ControlShape {
                start_value: ParamValue::new(0.1).unwrap(),
                end_value: ParamValue::new(0.9).unwrap(),
                interpolation: if index % 2 == 0 {
                    ControlInterpolation::Linear
                } else {
                    ControlInterpolation::Step
                },
                quantization: if index == 3 {
                    ParamQuantization::stepped(4)
                } else {
                    None
                },
            },
            plan_generation: PlanGeneration::new(1),
        })
        .collect()
}

#[test]
#[cfg(debug_assertions)]
fn rt_control_chunk_resolve_and_materialize_do_not_allocate() {
    // Construction allocates the segment list and the pre-sized
    // scratch — outside the measured window, like activation-time
    // preallocation (design D6).
    let segments = stream_segments();
    let grid = ControlChunkGrid::new(GRID_STRIDE).unwrap();
    let mut resolved = vec![
        ResolvedControlSegment {
            target: ParamId(0),
            start_tick: 0,
            end_tick: 0,
            shape: ControlShape {
                start_value: ParamValue::new(0.0).unwrap(),
                end_value: ParamValue::new(0.0).unwrap(),
                interpolation: ControlInterpolation::Step,
                quantization: None,
            },
        };
        STREAMS
    ];
    let mut event_scratch = vec![
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        );
        grid.max_events_per_call(CALL_FRAMES, STREAMS)
    ];
    let mut priming_scratch = vec![
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        );
        STREAMS
    ];
    // The composed path consumes the same activation-sized scratch —
    // the plan build itself is non-RT and stays outside the window.
    let plan = ControlChunkPlan::new(frame_base(), grid, segments.clone())
        .expect("stream segments satisfy the plan invariants");

    let base = frame_base();
    assert_no_alloc::assert_no_alloc(|| {
        for block in 0..8_u64 {
            let call_start = i64::try_from(block).unwrap() * i64::from(CALL_FRAMES);
            let stats =
                resolve_control_segments(&segments, base, PlanGeneration::new(1), &mut resolved);
            debug_assert_eq!(stats.resolved, STREAMS);
            let delivery = materialize_control_chunks(
                &resolved[..stats.resolved],
                call_start,
                CALL_FRAMES,
                grid,
                &mut event_scratch,
            )
            .expect("activation-sized scratch covers the grid bound");
            debug_assert!(delivery.events.len() <= event_scratch.len());
            let priming = materialize_control_chunk_priming(
                &resolved[..stats.resolved],
                call_start,
                CALL_FRAMES,
                grid,
                &mut priming_scratch,
            )
            .expect("activation-sized scratch covers the stream bound");
            debug_assert!(priming.events.len() <= priming_scratch.len());

            let call = materialize_control_chunk_call(
                &plan,
                call_start,
                CALL_FRAMES,
                PlanGeneration::new(1),
                ControlChunkCallScratch {
                    resolved: resolved.as_mut_slice(),
                    priming: priming_scratch.as_mut_slice(),
                    chunks: event_scratch.as_mut_slice(),
                },
            )
            .expect("activation-sized scratch covers the grid bound");
            debug_assert_eq!(call.resolve.resolved, STREAMS);
            debug_assert!(
                call.chunks.events.len() <= grid.max_events_per_call(CALL_FRAMES, STREAMS)
            );
            debug_assert!(call.priming.events.len() <= STREAMS);
        }
    });
}

/// The chunk wire must never claim a precision class it did not earn:
/// only a per-sample grid reaches [`ControlDeliveryClass::AudioRateStream`];
/// every coarser stride is honestly `FrameAccurateEvent` — the
/// capability gate (`check_param_write_delivery`) remains the only
/// path that can certify `Verified`.
#[test]
fn chunk_grid_delivered_class_is_stride_conditioned() {
    let grid = ControlChunkGrid::new(CALL_FRAMES).unwrap();
    assert_eq!(grid.max_grid_points(CALL_FRAMES), 1);
    assert_eq!(
        grid.delivered_class(),
        ControlDeliveryClass::FrameAccurateEvent
    );
    assert_eq!(
        ControlChunkGrid::new(1).unwrap().delivered_class(),
        ControlDeliveryClass::AudioRateStream
    );
}

// ---- held-value priming: seek-equivalence oracle ----
//
// The PoC measurement (`control_delivery_poc`'s
// `seek_reprime_reproduces_sequential_values`) established that a
// seeked chunk stream must reproduce the sequential held-value
// trajectory bitwise. These tests lift that property onto the
// contract wire: `materialize_control_chunk_priming` +
// `materialize_control_chunks` for one call must deliver the same
// per-frame held values continuous sequential delivery produced.

const SEEK_PARAMS: usize = 4;
const SEEK_CALLS: u64 = 9; // 9 * 512 = 4608 frames of continuous run

fn law_segment(target: u32, start: i64, end: i64, from: f64, to: f64) -> ControlStreamSegment {
    ControlStreamSegment {
        target: ParamId(target),
        start: MediaTime::new(start, frame_base()),
        end: MediaTime::new(end, frame_base()),
        domain: ControlRateDomain::TransportFrame,
        shape: ControlShape {
            start_value: ParamValue::new(from).unwrap(),
            end_value: ParamValue::new(to).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        },
        plan_generation: PlanGeneration::new(1),
    }
}

fn step_segment(target: u32, start: i64, end: i64, held: f64) -> ControlStreamSegment {
    ControlStreamSegment {
        target: ParamId(target),
        start: MediaTime::new(start, frame_base()),
        end: MediaTime::new(end, frame_base()),
        domain: ControlRateDomain::TransportFrame,
        shape: ControlShape {
            start_value: ParamValue::new(held).unwrap(),
            end_value: ParamValue::new(held).unwrap(),
            interpolation: ControlInterpolation::Step,
            quantization: None,
        },
        plan_generation: PlanGeneration::new(1),
    }
}

/// A segment whose declared quantization cannot materialize —
/// `Stepped { steps: 1 }` passes `resolve_control_segments` (it
/// filters `Enumerated` only) yet `ParamQuantization::apply` rejects
/// it at every point, so continuous delivery skips it everywhere.
fn unmaterializable_segment(target: u32, start: i64, end: i64) -> ControlStreamSegment {
    ControlStreamSegment {
        target: ParamId(target),
        start: MediaTime::new(start, frame_base()),
        end: MediaTime::new(end, frame_base()),
        domain: ControlRateDomain::TransportFrame,
        shape: ControlShape {
            start_value: ParamValue::new(0.8).unwrap(),
            end_value: ParamValue::new(0.8).unwrap(),
            interpolation: ControlInterpolation::Step,
            quantization: Some(ParamQuantization::Stepped { steps: 1 }),
        },
        plan_generation: PlanGeneration::new(1),
    }
}

/// Four streams exercising every priming edge: a full-range ramp, a
/// segment boundary mid-stream, an island that starts and ends inside
/// the run, and a materializable ramp overlapped by an
/// unmaterializable segment — the case where the newest covering
/// segment cannot emit and an earlier one carries the held value.
fn oracle_segments() -> Vec<ControlStreamSegment> {
    vec![
        law_segment(0, 0, 4_096, 0.1, 0.9),
        law_segment(1, 0, 2_048, 0.2, 0.5),
        step_segment(1, 2_048, 4_096, 0.7),
        law_segment(2, 1_024, 3_072, 0.3, 0.6),
        law_segment(3, 0, 4_096, 0.05, 0.95),
        unmaterializable_segment(3, 1_024, 3_072),
    ]
}

fn resolve_all(segments: &[ControlStreamSegment]) -> Vec<ResolvedControlSegment> {
    let mut out = vec![
        ResolvedControlSegment {
            target: ParamId(0),
            start_tick: 0,
            end_tick: 0,
            shape: ControlShape {
                start_value: ParamValue::new(0.0).unwrap(),
                end_value: ParamValue::new(0.0).unwrap(),
                interpolation: ControlInterpolation::Step,
                quantization: None,
            },
        };
        segments.len()
    ];
    let stats = resolve_control_segments(segments, frame_base(), PlanGeneration::new(1), &mut out);
    assert_eq!(stats.resolved, segments.len());
    assert_eq!(stats.capacity_dropped, 0);
    out.truncate(stats.resolved);
    out
}

/// Applies one call's events (priming first, then chunks — the merge
/// order the wiring contract requires) to `held` and records the
/// per-param held value at every frame.
fn deliver_call(
    priming: &[Event],
    chunks: &[Event],
    call_frames: u32,
    held: &mut [f64],
) -> Vec<Vec<f64>> {
    let mut merged = Vec::with_capacity(priming.len() + chunks.len());
    merged.extend_from_slice(priming);
    merged.extend_from_slice(chunks);
    let mut per_param = vec![Vec::with_capacity(usize::try_from(call_frames).unwrap()); held.len()];
    let mut next = 0_usize;
    for frame in 0..call_frames {
        while next < merged.len() && merged[next].frame_offset() == frame {
            if let EventKind::ParamValue(param) = merged[next].kind() {
                held[param.param_id.0 as usize] = param.value.get();
            }
            next += 1;
        }
        for (index, value) in held.iter().enumerate() {
            per_param[index].push(*value);
        }
    }
    per_param
}

#[test]
fn chunk_priming_restores_continuous_held_values_after_seek() {
    let segments = resolve_all(&oracle_segments());
    let grid = ControlChunkGrid::new(GRID_STRIDE).unwrap();
    let mut chunk_scratch = vec![
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        );
        grid.max_events_per_call(CALL_FRAMES, segments.len())
    ];
    let mut priming_scratch = vec![
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        );
        segments.len()
    ];

    // Continuous sequential delivery: no priming, every call in
    // order — the reference trajectory.
    let mut continuous = vec![Vec::new(); SEEK_PARAMS];
    let mut held = vec![0.5_f64; SEEK_PARAMS];
    for call in 0..SEEK_CALLS {
        let call_start = i64::try_from(call).unwrap() * i64::from(CALL_FRAMES);
        let chunks = materialize_control_chunks(
            &segments,
            call_start,
            CALL_FRAMES,
            grid,
            &mut chunk_scratch,
        )
        .expect("activation-sized scratch covers the grid bound");
        let per_param = deliver_call(&[], chunks.events.as_slice(), CALL_FRAMES, &mut held);
        for (index, frames) in per_param.into_iter().enumerate() {
            continuous[index].extend(frames);
        }
    }
    assert_eq!(
        continuous.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![usize::try_from(SEEK_CALLS).unwrap() * CALL_FRAMES as usize; SEEK_PARAMS]
    );

    // Seek/activation discontinuities: one call at an arbitrary
    // position, primed then chunked. Expected priming counts lock
    // the semantics — a target primes only when an *emitting* grid
    // point exists strictly before the call start — and the expected
    // skip counts lock the unmaterializable-overlap rule: param 3's
    // `Stepped { steps: 1 }` segment covers the reference point (and
    // is counted) exactly when that point lies inside [1024, 3072).
    for (seek_start, expected_priming, expected_skipped) in [
        (0_i64, 0_usize, 0_usize),
        (1_024, 3, 0), // param 2 still has no history; unmat starts at 1024
        (2_048, 4, 1),
        (2_050, 4, 1), // non-grid-aligned call start
        (3_072, 4, 1), // 3040 is still inside the unmat segment
        (3_500, 4, 0), // past the island's end: held value persists
        (4_000, 4, 0), // inside the last call of the continuous run
    ] {
        let mut held = vec![0.5_f64; SEEK_PARAMS];
        let priming = materialize_control_chunk_priming(
            &segments,
            seek_start,
            CALL_FRAMES,
            grid,
            &mut priming_scratch,
        )
        .expect("activation-sized scratch covers the stream bound");
        assert_eq!(
            priming.events.len(),
            expected_priming,
            "priming count at call start {seek_start}"
        );
        assert_eq!(
            priming.skipped_values, expected_skipped,
            "skipped count at call start {seek_start}"
        );
        let priming_events = priming.events.as_slice().to_vec();
        let chunks = materialize_control_chunks(
            &segments,
            seek_start,
            CALL_FRAMES,
            grid,
            &mut chunk_scratch,
        )
        .expect("activation-sized scratch covers the grid bound");
        let per_param = deliver_call(
            &priming_events,
            chunks.events.as_slice(),
            CALL_FRAMES,
            &mut held,
        );
        for (param, frames) in per_param.iter().enumerate() {
            for (frame, value) in frames.iter().enumerate() {
                let absolute = usize::try_from(seek_start).unwrap() + frame;
                assert_eq!(
                    *value, continuous[param][absolute],
                    "param {param} frame {absolute} (call start {seek_start})"
                );
            }
        }
    }
}

// ---- composed path: ControlChunkPlan + materialize_control_chunk_call +
// merge_call_events ----
//
// The same seek-equivalence oracle lifted one level up: the plan-side
// product (`ControlChunkPlan`) and the per-call composition
// (`materialize_control_chunk_call`) must deliver, through the real
// `merge_call_events` merge the node wiring will use, bitwise
// identical held values to continuous sequential delivery.

fn event_seed() -> Event {
    Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.0).unwrap(),
        }),
    )
}

fn resolved_seed() -> ResolvedControlSegment {
    ResolvedControlSegment {
        target: ParamId(0),
        start_tick: 0,
        end_tick: 0,
        shape: ControlShape {
            start_value: ParamValue::new(0.0).unwrap(),
            end_value: ParamValue::new(0.0).unwrap(),
            interpolation: ControlInterpolation::Step,
            quantization: None,
        },
    }
}

/// Activation-sized scratch for the composed path — sized once from
/// [`ControlChunkPlan::call_scratch_bounds`] plus merge headroom.
struct CallScratches {
    resolved: Vec<ResolvedControlSegment>,
    priming: Vec<Event>,
    chunks: Vec<Event>,
    merge: Vec<Event>,
    src: Vec<u8>,
    order: Vec<u16>,
}

impl CallScratches {
    fn new(plan: &ControlChunkPlan, call_frames: u32) -> Self {
        let bounds = plan.call_scratch_bounds(call_frames);
        Self {
            resolved: vec![resolved_seed(); bounds.resolved],
            priming: vec![event_seed(); bounds.priming],
            chunks: vec![event_seed(); bounds.chunks],
            merge: vec![event_seed(); bounds.priming + bounds.chunks],
            src: vec![0_u8; bounds.priming + bounds.chunks],
            order: vec![0_u16; MERGE_ORDER_SCRATCH_U16_LEN],
        }
    }
}

/// One composed call end-to-end: resolve → priming → chunks inside
/// `materialize_control_chunk_call`, then the returned sources merged
/// by the real `merge_call_events` in `merge_sources` order, then
/// applied to `held` per frame. Returns the per-param frame values.
fn deliver_composed_call(
    plan: &ControlChunkPlan,
    call_start: i64,
    call_frames: u32,
    held: &mut [f64],
    scratches: &mut CallScratches,
) -> Vec<Vec<f64>> {
    let CallScratches {
        resolved,
        priming,
        chunks,
        merge,
        src,
        order,
    } = scratches;
    let delivery = materialize_control_chunk_call(
        plan,
        call_start,
        call_frames,
        PlanGeneration::new(1),
        ControlChunkCallScratch {
            resolved: resolved.as_mut_slice(),
            priming: priming.as_mut_slice(),
            chunks: chunks.as_mut_slice(),
        },
    )
    .expect("activation-sized scratch covers the grid bound");
    assert_eq!(delivery.resolve.resolved, plan.segments().len());
    let sources = delivery.merge_sources();
    let outcome = merge_call_events(
        &sources,
        merge.as_mut_slice(),
        src.as_mut_slice(),
        order.as_mut_slice(),
    )
    .expect("bounded merge sources");
    assert_eq!(outcome.truncated, 0);
    deliver_call(&[], outcome.events, call_frames, held)
}

#[test]
fn chunk_call_delivery_reproduces_seek_held_values() {
    let plan = ControlChunkPlan::new(
        frame_base(),
        ControlChunkGrid::new(GRID_STRIDE).unwrap(),
        oracle_segments(),
    )
    .expect("oracle segments satisfy the plan invariants");
    let mut scratches = CallScratches::new(&plan, CALL_FRAMES);

    // Continuous sequential delivery through the composed path —
    // the reference trajectory (priming re-emits the already-held
    // value, so the trajectory is identical to unprimed delivery).
    let mut continuous = vec![Vec::new(); SEEK_PARAMS];
    let mut held = vec![0.5_f64; SEEK_PARAMS];
    for call in 0..SEEK_CALLS {
        let call_start = i64::try_from(call).unwrap() * i64::from(CALL_FRAMES);
        let per_param =
            deliver_composed_call(&plan, call_start, CALL_FRAMES, &mut held, &mut scratches);
        for (index, frames) in per_param.into_iter().enumerate() {
            continuous[index].extend(frames);
        }
    }

    // Seek/activation discontinuities through the same composed
    // path — merge_call_events applies the priming-before-chunks
    // order `merge_sources` guarantees.
    for seek_start in [0_i64, 1_024, 2_048, 2_050, 3_072, 3_500, 4_000] {
        let mut held = vec![0.5_f64; SEEK_PARAMS];
        let per_param =
            deliver_composed_call(&plan, seek_start, CALL_FRAMES, &mut held, &mut scratches);
        for (param, frames) in per_param.iter().enumerate() {
            for (frame, value) in frames.iter().enumerate() {
                let absolute = usize::try_from(seek_start).unwrap() + frame;
                assert_eq!(
                    *value, continuous[param][absolute],
                    "param {param} frame {absolute} (call start {seek_start})"
                );
            }
        }
    }
}
