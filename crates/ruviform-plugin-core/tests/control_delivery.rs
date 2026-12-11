//! rf#318 Event Chunks wire — RT-contract checks for the contract
//! skeleton's materialization path (ADR
//! `issue-318-audio-rate-control-chunk-wire`): resolution and
//! materialization must stay allocation-free inside the measured
//! window (design D6: bounded scratch preallocated at activation,
//! slices only on the hot path).

use ruviform_media_core::{MediaTime, PlanGeneration, TimeBase};
use ruviform_plugin_core::{
    ControlChunkGrid, ControlDeliveryClass, ControlInterpolation, ControlRateDomain, ControlShape,
    ControlStreamSegment, Event, EventKind, ParamEvent, ParamId, ParamQuantization, ParamValue,
    materialize_control_chunks, resolve_control_segments,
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
        ruviform_plugin_core::ResolvedControlSegment {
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
