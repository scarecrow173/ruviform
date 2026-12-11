//! rf#318 `PoC` scaffolding RT-contract checks — the delivery-method
//! measurement paths must stay allocation-free inside the measured
//! window (design D6: bounded scratch preallocated at construction,
//! slices only on the hot path).
//!
//! The `PoC` module is `#[doc(hidden)]` scaffolding, not a production
//! API — this lane exists so the *shape* the benchmark measures is
//! verified against the same no-alloc rule the real delivery path
//! will be held to.

use ruviform_audio_plugin_bridge::control_delivery_poc::{
    BufferDelivery, ChunkDelivery, ControlDeliveryScenario, F32BufferDelivery, PocRampDescriptor,
    RampDelivery, SegmentLawDelivery,
};

/// `assert_no_alloc` measurement window — same allocator-disable
/// pattern as `tests/scheduled_control.rs` (Issue #1200).
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const SCENARIO: ControlDeliveryScenario = ControlDeliveryScenario::RF_TEST_48K_512;
const FRAMES: usize = SCENARIO.block_frames;
const FRAMES_U64: u64 = FRAMES as u64;

fn descriptor_scratch() -> Vec<PocRampDescriptor> {
    vec![
        PocRampDescriptor {
            param_id: 0,
            at_frame: 0,
            start_value: 0.0,
            end_value: 0.0,
            interpolation: ruviform_plugin_core::ControlInterpolation::Linear,
        };
        SCENARIO.stream_count * FRAMES.div_ceil(usize::try_from(SCENARIO.segment_frames()).unwrap())
            + SCENARIO.stream_count
    ]
}

#[test]
#[cfg(debug_assertions)]
fn rt_control_delivery_poc_paths_do_not_allocate() {
    // Construction allocates the pre-sized scratch — outside the
    // measured window, like activation-time preallocation (D6).
    let mut ramp = RampDelivery::new(SCENARIO, 0);
    let mut chunks = ChunkDelivery::new(SCENARIO, 0);
    let mut buffer = BufferDelivery::new(SCENARIO);
    let mut buffer_f32 = F32BufferDelivery::new(SCENARIO);
    let mut law = SegmentLawDelivery::new(SCENARIO, 0);
    let mut applied = vec![0.0; SCENARIO.stream_count * FRAMES];
    let mut descriptors = descriptor_scratch();

    assert_no_alloc::assert_no_alloc(|| {
        for block in 0..8u64 {
            let start = block * FRAMES_U64;
            ramp.produce_block(start, FRAMES_U64, &mut descriptors);
            ramp.consume_block(FRAMES, &mut applied);
            chunks.produce_block(start, FRAMES_U64);
            chunks.consume_block(FRAMES, &mut applied);
            buffer.produce_block(start, FRAMES);
            buffer.consume_block(FRAMES, &mut applied);
            buffer_f32.produce_block(start, FRAMES);
            buffer_f32.consume_block(FRAMES, &mut applied);
            law.produce_block(start, FRAMES_U64, &mut descriptors);
            law.consume_block(FRAMES, &mut applied);
        }
    });
}
