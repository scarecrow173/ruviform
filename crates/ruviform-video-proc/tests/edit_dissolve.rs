//! Project two edit sources, then hand decoded frames to the unchanged pixel kernel.
use ruviform_edit::{
    ClipAttributes, ClipSource, ClipSpec, Error, Timeline, TrackKind, VideoDissolve,
};
use ruviform_media_core::{MediaDuration, MediaRange, MediaTime, TimeBase};
use ruviform_video_core::{ColorRange, PixelFormat, VideoFrame};
use ruviform_video_proc::Crossfade;

fn time(n: i64) -> MediaTime {
    MediaTime::new(n, TimeBase::new(1, 25).unwrap())
}
fn range(start: i64, len: i64) -> MediaRange {
    MediaRange::new(time(start), MediaDuration::new(len, time(0).base()))
}
fn spec(start: i64, src: i64) -> ClipSpec {
    ClipSpec {
        source: ClipSource(u64::try_from(src).unwrap()),
        range: range(start, 8),
        source_range: range(src, 8),
        attributes: ClipAttributes::Video { opacity: 1.0 },
    }
}
fn frame(code: u8, pts: MediaTime) -> VideoFrame {
    let mut image = VideoFrame::new_owned(PixelFormat::Rgba8, 1, 1, pts).unwrap();
    image
        .plane_mut(0)
        .unwrap()
        .row_mut(0)
        .unwrap()
        .copy_from_slice(&[code, code, code, 255]);
    let mut color = image.color();
    color.range = ColorRange::Full;
    image.set_color(color);
    image
}
fn render(d: VideoDissolve, from: &VideoFrame, to: &VideoFrame) -> Option<VideoFrame> {
    let shape = |f: &VideoFrame| (f.format(), f.width(), f.height(), f.color());
    if shape(from) != shape(to) || from.pts() != d.from_time || to.pts() != d.to_time {
        return None;
    }
    let e = u128::from(d.elapsed_ticks);
    let n = u128::from(d.duration_ticks);
    if e >= n {
        return None;
    }
    let q = u8::try_from((510 * e + n) / (2 * n)).ok()?;
    let mut out = frame(0, time(-1));
    Crossfade::new()
        .process(from, to, &mut out, f32::from(q) / 255.0)
        .ok()?;
    assert_eq!(out.pts(), from.pts());
    out.set_pts(d.at);
    out.set_duration(Some(MediaDuration::new(1, d.at.base())));
    Some(out)
}

#[test]
fn dissolve_keeps_the_normal_winner_and_restores_output_timing() {
    let mut tl = Timeline::new(time(0).base());
    let tr = tl.add_track(TrackKind::Video);
    let a = tl.insert_clip(tr, spec(0, 100)).unwrap();
    let b = tl.insert_clip(tr, spec(4, 200)).unwrap();
    for i in [3, 8] {
        assert_eq!(tl.evaluate_video_dissolve(tr, a, b, time(i)), Ok(None));
    }
    for (i, code) in (4..8).zip([0, 64, 128, 191]) {
        let d = tl
            .evaluate_video_dissolve(tr, a, b, time(i))
            .unwrap()
            .unwrap();
        assert_eq!(
            (d.from, d.to, d.from_source, d.to_source),
            (a, b, ClipSource(100), ClipSource(200))
        );
        assert_eq!((d.from_time, d.to_time), (time(100 + i), time(196 + i)));
        assert_eq!(tl.evaluate(time(i)).unwrap().active[0].clip, b);
        let black = frame(0, d.from_time);
        let mut white = frame(255, d.to_time);
        let out = render(d, &black, &white).unwrap();
        assert_eq!(
            out.plane(0).unwrap().row(0).unwrap(),
            [code, code, code, 255]
        );
        assert_eq!(out.pts(), time(i));
        assert_eq!(out.duration(), Some(MediaDuration::new(1, time(0).base())));
        let mut color = white.color();
        color.range = ColorRange::Limited;
        white.set_color(color);
        assert!(render(d, &black, &white).is_none());
    }
    let last = tl.evaluate(time(8)).unwrap().active[0];
    assert_eq!(last.clip, b);
    assert_eq!(
        frame(255, last.source_range.start())
            .plane(0)
            .unwrap()
            .row(0)
            .unwrap(),
        [255; 4]
    );
}

#[test]
fn validates_whole_overlap_again_after_edits() {
    let mut tl = Timeline::new(time(0).base());
    let tr = tl.add_track(TrackKind::Video);
    let a = tl.insert_clip(tr, spec(-8, 100)).unwrap();
    let b = tl.insert_clip(tr, spec(-4, 200)).unwrap();
    let at = MediaTime::new(-7, TimeBase::new(1, 50).unwrap());
    let project = |tl: &Timeline| tl.evaluate_video_dissolve(tr, a, b, at);
    assert_eq!(project(&tl).unwrap().unwrap().at, time(-4));
    assert_eq!(
        tl.evaluate_video_dissolve(tr, b, a, at),
        Err(Error::InvalidRange("transition"))
    );
    assert_eq!(
        tl.evaluate_video_dissolve(tr, a, a, at),
        Err(Error::InvalidValue("clip"))
    );
    let c = tl.insert_clip(tr, spec(0, 300)).unwrap();
    assert!(project(&tl).unwrap().is_some());
    tl.move_clip(tr, c, time(-1)).unwrap();
    let before = tl.clone();
    assert_eq!(
        project(&tl),
        Err(Error::InvalidValue("ambiguous_transition"))
    );
    assert_eq!(tl.tracks(), before.tracks());
    tl.remove_clip(tr, c).unwrap();
    tl.set_track_enabled(tr, false).unwrap();
    assert_eq!(project(&tl), Ok(None));
    tl.set_track_enabled(tr, true).unwrap();
    tl.move_clip(tr, b, time(0)).unwrap();
    assert_eq!(project(&tl), Err(Error::InvalidRange("transition")));
    tl.remove_clip(tr, b).unwrap();
    assert_eq!(project(&tl), Err(Error::ClipNotFound));
    let c = tl
        .insert_clip(
            tr,
            ClipSpec {
                attributes: ClipAttributes::Video { opacity: 0.5 },
                ..spec(-4, 200)
            },
        )
        .unwrap();
    assert_eq!(
        tl.evaluate_video_dissolve(tr, a, c, at),
        Err(Error::InvalidValue("opacity"))
    );
}

#[test]
fn rounded_empty_source_is_not_a_frame() {
    let mut tl = Timeline::new(time(0).base());
    let tr = tl.add_track(TrackKind::Video);
    let coarse = TimeBase::new(2, 25).unwrap();
    let mut first = spec(0, 100);
    first.source_range =
        MediaRange::new(MediaTime::new(100, coarse), MediaDuration::new(4, coarse));
    let a = tl.insert_clip(tr, first).unwrap();
    let b = tl.insert_clip(tr, spec(4, 200)).unwrap();
    assert_eq!(
        tl.evaluate_video_dissolve(tr, a, b, time(6))
            .unwrap()
            .unwrap()
            .from_time,
        MediaTime::new(103, coarse)
    );
    assert_eq!(
        tl.evaluate_video_dissolve(tr, a, b, time(7)),
        Err(Error::InvalidRange("source_range"))
    );
}
