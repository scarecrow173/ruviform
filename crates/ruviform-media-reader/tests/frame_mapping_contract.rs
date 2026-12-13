//! Public reader mapping: invalid input never wraps into an unrelated clip.
use ruviform_media_reader::{EngineFrame, FrameMap, RequestedRange, SourceFrame};

// assert_no_alloc uses its pass-through implementation in release builds.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn ratio(num: u32, den: u32) -> FrameMap {
    FrameMap {
        num,
        den,
        ..FrameMap::linear(3, 6)
    }
}

#[test]
fn rt_frame_map_invalid_rate_is_not_a_position() {
    for num in [0, 1, u32::MAX] {
        let invalid = ratio(num, 0);
        let at = EngineFrame(6);
        assert_eq!(invalid.engine_to_source(at), None);
        assert_eq!(invalid.source_range(at, 0), None);
        assert_eq!(invalid.source_range(at, 2), None);
    }
}

#[test]
fn rt_frame_map_checks_engine_time_even_when_the_source_is_paused() {
    let paused = ratio(0, 1);
    let last = EngineFrame(u64::MAX);
    let held = Some(RequestedRange {
        start: SourceFrame(3),
        frames: 0,
    });
    assert_eq!(paused.source_range(last, 0), held);
    assert_eq!(paused.source_range(EngineFrame(1), u64::MAX - 1), held);
    assert_eq!(paused.source_range(last, 1), None);
    assert_eq!(paused.source_range(EngineFrame(1), u64::MAX), None);
}

#[test]
fn rt_frame_map_uses_two_representable_source_boundaries() {
    let limit = u64::MAX;
    for (map, at, duration, expected) in [
        (FrameMap::linear(-3, 0), 2, 2, None),
        (FrameMap::linear(-3, 0), 3, 0, Some((0, 0))),
        (FrameMap::linear(0, 0), 0, limit, Some((0, limit))),
        (FrameMap::linear(2, 0), limit - 2, 1, None),
        // Signed offsets are divided before adding the clip offset.
        // [-3, 1) at half speed advances one frame, not two.
        (ratio(1, 2), 3, 4, Some((2, 1))),
        (ratio(1, 2), 6, 1, Some((3, 0))),
        (ratio(2, 1), 5, 3, Some((1, 6))),
        (ratio(2, 1), limit, 0, None),
    ] {
        let got = map.source_range(EngineFrame(at), duration);
        assert_eq!(got.map(|span| (span.start.0, span.frames)), expected);
    }
}

#[test]
fn rt_frame_map_hot_path_needs_no_allocation() {
    let at = std::hint::black_box(EngineFrame(6));
    let map = ratio(1, 2);
    let actual =
        assert_no_alloc::assert_no_alloc(|| (map.engine_to_source(at), map.source_range(at, 3)));
    assert_eq!(actual.0, Some(SourceFrame(3)));
    assert_eq!(actual.1.map(|span| span.frames), Some(1));
}
