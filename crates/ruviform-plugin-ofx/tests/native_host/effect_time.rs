//! Sequence, Render and output commit share a single effect-relative time.
use super::{
    BEGIN_RENDER, END_RENDER, FAIL_BEGIN_RENDER, FAIL_END_RENDER, FAIL_RENDER, RENDER, admit,
    count, fixture_ffi::Fixture, guarded, padded_frame, padding, pattern_input,
    processing_instance,
};
use ruviform_media_core::{FrameRate, MediaDuration, MediaTime, TimeBase};
use ruviform_plugin_core::{VideoPluginInstance, VideoProcessConfig};
use ruviform_plugin_ofx::{OfxError, OfxHost};
use ruviform_video_core::{ColorInfo, ColorPrimaries, PixelFormat, VideoFrame};

const DEFAULT_BEGIN: i32 = 1 << 19;
const DEFAULT_END: i32 = 1 << 20;
const DEFAULT_RENDER: i32 = 1 << 21;

fn snapshot(frame: &VideoFrame) -> (Vec<u8>, MediaTime, Option<MediaDuration>, ColorInfo) {
    (
        frame.plane(0).expect("plane").data().to_vec(),
        frame.pts(),
        frame.duration(),
        frame.color(),
    )
}

fn source() -> VideoFrame {
    let mut input = pattern_input();
    input.set_pts(MediaTime::new(123, TimeBase::COMMON_90K));
    input.set_color(ColorInfo {
        primaries: ColorPrimaries::Bt2020,
        ..ColorInfo::default()
    });
    input
}

fn sentinel() -> VideoFrame {
    let mut output = padded_frame(&[0x55; 16]);
    output.set_pts(MediaTime::new(777, TimeBase::COMMON_90K));
    output.set_duration(Some(MediaDuration::new(444, TimeBase::COMMON_90K)));
    output
}

#[test]
fn effect_time_is_frame_based_even_when_repeated_or_reversed() {
    let _lock = guarded();
    let fixture = Fixture::new(0);
    let mut host = OfxHost::new().expect("host");
    let library = admit(&mut host);
    for (num, den, points) in [
        (
            24,
            1,
            &[(1, 2, 12.0), (1, 48, 0.5), (1, 48, 0.5), (-1, 48, -0.5)][..],
        ),
        (30_000, 1001, &[(1001, 30_000, 1.0)][..]),
        (60, 1, &[(0, 1, 0.0)][..]),
    ] {
        let mut instance = library.create_instance(0).expect("instance");
        let config = VideoProcessConfig::new(
            PixelFormat::Rgba8,
            2,
            2,
            FrameRate::new(num, den).expect("rate"),
        )
        .expect("config");
        instance.initialize(&config).expect("init");
        instance.activate().expect("activate");
        instance.start_processing().expect("start");
        for &(value, scale, expected) in points {
            let at = MediaTime::new(value, TimeBase::new(1, scale).expect("base"));
            for duration in [None, Some(MediaDuration::new(3000, TimeBase::COMMON_90K))] {
                let mut input = source();
                input.set_duration(duration);
                let before = snapshot(&input);
                let mut output = sentinel();
                instance.render(&input, &mut output, at).expect("render");
                let t = fixture.last_render_time();
                assert!((t - expected).abs() < 1e-12);
                assert_eq!(
                    fixture.sequence().map(f64::to_bits),
                    [t, t, 1.0, t, t, 1.0].map(f64::to_bits)
                );
                assert_eq!(snapshot(&input), before);
                assert_eq!(output.pts(), at);
                assert_eq!(output.duration(), duration);
                assert_eq!(output.color(), input.color());
                assert_eq!(padding(&output), &[0xAA; 8]);
            }
        }
        instance.stop_processing().expect("stop");
        instance.deactivate().expect("deactivate");
        instance.destroy().expect("destroy");
    }
}

#[test]
fn bracket_commits_exactly_four_of_eighteen_status_combinations() {
    let _lock = guarded();
    let fixture = Fixture::new(0);
    let (_host, _library, mut instance) = processing_instance(&fixture, 0);
    let input = source();
    let original = snapshot(&input);
    let at = MediaTime::new(-1, TimeBase::COMMON_90K);
    let calls = || [BEGIN_RENDER, RENDER, END_RENDER].map(|event| count(event, 0));
    let mut commits = 0;
    for begin in [0, FAIL_BEGIN_RENDER, DEFAULT_BEGIN] {
        for render in [0, FAIL_RENDER] {
            for end in [0, FAIL_END_RENDER, DEFAULT_END] {
                fixture.mode(begin | render | end);
                let mut output = sentinel();
                let before = snapshot(&output);
                let [b, r, e] = calls();
                let result = instance.render(&input, &mut output, at);
                let entered = usize::from(begin != FAIL_BEGIN_RENDER);
                assert_eq!(calls(), [b + 1, r + entered, e + entered]);
                assert_eq!(snapshot(&input), original);
                if entered == 1 && render == 0 && end != FAIL_END_RENDER {
                    result.expect("commit");
                    commits += 1;
                    assert_ne!(snapshot(&output).0, before.0);
                    assert_eq!(padding(&output), &[0xAA; 8]);
                    assert_eq!(
                        (output.pts(), output.duration(), output.color()),
                        (at, input.duration(), input.color())
                    );
                } else {
                    assert_eq!(snapshot(&output), before);
                    if entered == 1 && render == 0 {
                        assert!(matches!(result, Err(OfxError::InvalidValue(_))));
                    } else {
                        assert!(matches!(result, Err(OfxError::Native { status: 1, .. })));
                    }
                }
            }
        }
    }
    assert_eq!(commits, 4);
    fixture.mode(DEFAULT_RENDER);
    let mut output = sentinel();
    let before = snapshot(&output);
    assert!(instance.render(&input, &mut output, at).is_err());
    assert_eq!(snapshot(&output), before);
    let wrong = VideoFrame::new_owned(PixelFormat::Rgba8, 3, 2, at).expect("frame");
    let counts = calls();
    assert!(instance.render(&wrong, &mut output, at).is_err());
    assert_eq!(snapshot(&output), before);
    assert_eq!(calls(), counts);
}
