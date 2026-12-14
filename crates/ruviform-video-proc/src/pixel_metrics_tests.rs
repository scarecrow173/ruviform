use super::*;
use ScanLayout::Progressive;
use ruviform_media_core::{Error, MediaDuration, MediaTime, TimeBase};
use ruviform_video_core::{
    ColorInfo, ColorPrimaries, ColorRange, MatrixCoefficients, PixelFormat, SharedPlane,
    TransferCharacteristics, VideoFrame,
};

const Y: [u8; 15] = [0, 16, 20, 32, 40, 50, 60, 61, 62, 70, 80, 90, 100, 235, 255];
const WHOLE: LumaRect = LumaRect {
    x: 0,
    y: 0,
    width: 5,
    height: 3,
};
const F: PixelFormat = PixelFormat::Yuv420p;
fn image(format: PixelFormat, w: u32, h: u32, values: &[u8], padding: usize, uv: u8) -> VideoFrame {
    let (sx, sy) = format.chroma_subsampling().unwrap();
    let planes = (0..3)
        .map(|i| {
            let (width, height) = if i == 0 {
                (w, h)
            } else {
                (w.div_ceil(sx), h.div_ceil(sy))
            };
            let stride = width as usize + padding;
            let mut data = vec![253; stride * height as usize];
            for (row, target) in data.chunks_exact_mut(stride).enumerate() {
                if i == 0 {
                    target[..width as usize]
                        .copy_from_slice(&values[row * width as usize..(row + 1) * width as usize]);
                } else {
                    target[..width as usize].fill(uv);
                }
            }
            SharedPlane {
                data: data.into(),
                stride,
            }
        })
        .collect();
    let mut f = VideoFrame::from_shared_planes(format, w, h, MediaTime::ZERO, planes).unwrap();
    f.set_color(ColorInfo {
        primaries: ColorPrimaries::Bt709,
        transfer: TransferCharacteristics::Bt709,
        matrix: MatrixCoefficients::Bt709,
        range: ColorRange::Limited,
        hdr: None,
    });
    f
}
fn range(f: &mut VideoFrame, r: ColorRange) {
    f.set_color(ColorInfo {
        range: r,
        ..f.color()
    });
}
fn close(a: f64, b: f64, e: f64) {
    assert!((a - b).abs() <= e, "{a} != {b}");
}
#[test]
fn rt_process_luma_stats_no_alloc() {
    for format in [F, PixelFormat::Yuv422p, PixelFormat::Yuv444p] {
        let original = image(format, 5, 3, &Y, 0, 128);
        let mut padded = image(format, 5, 3, &Y, 13, 99);
        let plan = |roi, rows| LumaStats::prepare(format, 5, 3, roi, rows, 15).unwrap();
        let all = plan(WHOLE, RowSelection::All);
        let r = assert_no_alloc::assert_no_alloc(|| all.process(&original).unwrap());
        assert_eq!(r, all.process(&padded).unwrap());
        assert_eq!(
            (r.count, r.sum, r.min, r.max, r.under, r.over),
            (15, 1171, 0, 255, Some(1), Some(1))
        );
        close(r.mean, 1171.0 / 15.0, 1e-12);
        let roi = LumaRect {
            x: 1,
            width: 3,
            ..WHOLE
        };
        let get = |rows| plan(roi, rows).process(&original).unwrap();
        let (a, e, o) = (
            get(RowSelection::All),
            get(RowSelection::Even),
            get(RowSelection::Odd),
        );
        assert_eq!((a.sum, e.sum, o.sum), (676, 493, 183));
        for i in 0..256 {
            assert_eq!(a.bins[i], e.bins[i] + o.bins[i]);
        }
        assert_eq!(
            plan(
                LumaRect {
                    y: 1,
                    height: 2,
                    ..roi
                },
                RowSelection::Odd
            )
            .process(&original)
            .unwrap()
            .sum,
            183
        );
        range(&mut padded, ColorRange::Unspecified);
        assert_eq!(all.process(&padded).unwrap().under, None);
        assert_eq!(all.process(&original).unwrap(), r);
    }
}
#[test]
fn rejects_bad_regions_and_budget_before_measurement() {
    let check = |roi, rows, n| LumaStats::prepare(F, 5, 3, roi, rows, n);
    assert!(
        check(
            LumaRect {
                x: u32::MAX,
                ..WHOLE
            },
            RowSelection::All,
            15
        )
        .is_err()
    );
    assert!(check(LumaRect { height: 1, ..WHOLE }, RowSelection::Odd, 15).is_err());
    assert!(check(WHOLE, RowSelection::All, 14).is_err());
    assert!(check(LumaRect { width: 0, ..WHOLE }, RowSelection::All, 15).is_err());
    assert!(LumaStats::prepare(PixelFormat::Rgba8, 5, 3, WHOLE, RowSelection::All, 15).is_err());
    assert!(FrameErrorPlan::prepare(F, 5, 3, 26).is_err());
    assert!(FrameErrorPlan::prepare(F, u32::MAX, u32::MAX, u64::MAX).is_err());
}
#[test]
fn psnr_raw_reference_and_odd_chroma() {
    let a = image(F, 5, 3, &Y, 7, 128);
    let mut b = VideoFrame::new_owned(F, 5, 3, MediaTime::ZERO).unwrap();
    b.set_color(a.color());
    b.plane_mut(0).unwrap().data_mut().copy_from_slice(&Y);
    b.plane_mut(0).unwrap().row_mut(1).unwrap()[2] = 64;
    for i in 1..3 {
        b.plane_mut(i).unwrap().data_mut().fill(128);
    }
    b.plane_mut(1).unwrap().row_mut(0).unwrap()[0] = 124;
    let plan = FrameErrorPlan::prepare(F, 5, 3, 27).unwrap();
    let r = plan.measure(&a, &b, Progressive).unwrap();
    assert_eq!(r, plan.measure(&b, &a, Progressive).unwrap());
    for (plane, count, sse, db) in [
        (r.planes[0], 15, 9, 50.349_291),
        (r.planes[1], 6, 16, 43.871_116),
        (r.total, 27, 25, 48.465_041),
    ] {
        assert_eq!((plane.count, plane.sse), (count, sse));
        let Psnr::Db(value) = plane.psnr else {
            panic!("unexpected identity")
        };
        close(value, db, 1e-6);
    }
    assert_eq!(r.planes[2].psnr, Psnr::Identical);
    for (f, n) in [
        (F, 27),
        (PixelFormat::Yuv422p, 33),
        (PixelFormat::Yuv444p, 45),
    ] {
        let a = image(f, 5, 3, &[0; 15], 3, 0);
        let b = image(f, 5, 3, &[255; 15], 0, 255);
        let p = FrameErrorPlan::prepare(f, 5, 3, n).unwrap();
        assert_eq!(
            p.measure(&a, &b, Progressive).unwrap().total.psnr,
            Psnr::Db(0.0)
        );
        assert_eq!(
            p.measure(&b, &b, Progressive).unwrap().total.psnr,
            Psnr::Identical
        );
    }
}
#[test]
fn luma_ssim7_known_scores() {
    let pattern: Vec<u8> = (0..256)
        .map(|i| if (i / 16 + i % 16) % 2 == 1 { 255 } else { 0 })
        .collect();
    let inverse: Vec<u8> = pattern.iter().map(|x| 255 - x).collect();
    let mut impulse = [0; 256];
    impulse[8 * 16 + 8] = 255;
    let black = [0; 256];
    let plan = LumaSsim7::prepare(F, 16, 16, 100).unwrap();
    for (left, right, expected) in [
        (&pattern[..], &pattern[..], 1.0),
        (&black[..], &[10; 256][..], 0.061_054_904_814_441),
        (&pattern, &inverse, -0.995_575_493_464_158),
        (&black, &impulse, 0.514_086_964_656_083),
    ] {
        let mut x = image(F, 16, 16, left, 7, 111);
        let mut y = image(F, 16, 16, right, 0, 99);
        for r in [ColorRange::Limited, ColorRange::Full] {
            range(&mut x, r);
            range(&mut y, r);
            let res = plan.measure(&x, &y, Progressive).unwrap();
            assert_eq!(res.windows, 100);
            assert_eq!(res, plan.measure(&y, &x, Progressive).unwrap());
            close(res.mean_ssim, expected, 1e-12);
        }
    }
}
#[test]
fn luma_ssim7_extent() {
    for (w, h) in [(7, 7), (7, 8), (9, 9)] {
        let count = u64::from((w - 6) * (h - 6));
        let frame = image(F, w, h, &[0; 81], 3, 99);
        assert_eq!(
            LumaSsim7::prepare(F, w, h, count)
                .unwrap()
                .measure(&frame, &frame, Progressive)
                .unwrap()
                .windows,
            count
        );
        assert!(LumaSsim7::prepare(F, w, h, count - 1).is_err());
    }
    assert!(LumaSsim7::prepare(F, 7, 6, 1).is_err());
    assert!(LumaSsim7::prepare(F, u32::MAX, u32::MAX, u64::MAX).is_err());
}
#[test]
fn luma_ssim7_refuses_mismatch() {
    let mut a = image(F, 7, 7, &[0; 49], 0, 128);
    let mut b = image(F, 7, 7, &[0; 49], 1, 128);
    let err = |x: &VideoFrame, y: &VideoFrame, scan, reason| {
        assert_eq!(
            LumaSsim7::prepare(F, 7, 7, 1).unwrap().measure(x, y, scan),
            Err(Error::InvalidValue(reason))
        );
        assert_eq!(
            FrameErrorPlan::prepare(F, 7, 7, 81)
                .unwrap()
                .measure(x, y, scan),
            Err(Error::InvalidValue(reason))
        );
    };
    err(&a, &b, ScanLayout::Unknown, "scan");
    err(&a, &b, ScanLayout::Interlaced, "scan");
    b.set_pts(MediaTime::new(0, TimeBase::COMMON_90K));
    err(&a, &b, Progressive, "timing");
    b.set_pts(MediaTime::ZERO);
    b.set_duration(Some(MediaDuration::ZERO));
    err(&a, &b, Progressive, "timing");
    b.set_duration(None);
    range(&mut b, ColorRange::Full);
    err(&a, &b, Progressive, "color_mismatch");
    for color in [
        ColorInfo::default(),
        ColorInfo {
            transfer: TransferCharacteristics::Pq,
            ..a.color()
        },
        ColorInfo {
            transfer: TransferCharacteristics::Hlg,
            ..a.color()
        },
        ColorInfo {
            hdr: Some(ruviform_video_core::HdrMetadata::default()),
            ..a.color()
        },
    ] {
        a.set_color(color);
        err(&a, &a, Progressive, "unsupported_color");
    }
    err(&a, &image(F, 7, 8, &[0; 56], 0, 0), Progressive, "shape");
    err(
        &a,
        &image(PixelFormat::Yuv422p, 7, 7, &[0; 49], 0, 0),
        Progressive,
        "format",
    );
}
#[test]
fn delta_ignores_time_and_chroma_but_accounts_for_excursions() {
    let measure = |a: &[u8], b: &[u8], r| {
        let n = u32::try_from(a.len()).unwrap();
        let mut x = image(F, n, 1, a, 1, 100);
        let mut y = image(F, n, 1, b, 0, 150);
        y.set_pts(MediaTime::new(1, TimeBase::COMMON_90K));
        range(&mut x, r);
        range(&mut y, r);
        let p = LumaDeltaPlan::prepare(
            F,
            n,
            1,
            LumaRect {
                x: 0,
                y: 0,
                width: n,
                height: 1,
            },
            RowSelection::All,
            u64::from(n),
        )
        .unwrap();
        assert!(p.measure(&x, &y, ScanLayout::Interlaced).is_err());
        assert_no_alloc::assert_no_alloc(|| p.measure(&x, &y, Progressive).unwrap())
    };
    let full = ColorRange::Full;
    let limited = ColorRange::Limited;
    assert_eq!(
        measure(&[20, 20, 230, 230], &[230, 230, 20, 20], full).raw_sad,
        840
    );
    let r = measure(&[16, 16, 235, 235], &[0, 15, 236, 255], limited);
    assert_eq!((r.raw_sad, r.clipped_sad, r.out_of_range_pairs), (38, 0, 4));
    let mut b = [0; 1000];
    b[0] = 255;
    for (range, span) in [(full, 255), (limited, 219)] {
        let r = measure(&[0; 1000], &b, range);
        assert_eq!(
            (r.raw_sad, r.clipped_sad, r.denominator),
            (255, span, 1000 * span)
        );
        let mut two = b;
        two[1] = 255;
        let r = measure(&[0; 1000], &two, range);
        assert!(r.clipped_sad * 1000 > r.denominator);
    }
}

#[test]
fn selected_delta_matches_independent_anchor_scan() {
    for format in [F, PixelFormat::Yuv422p, PixelFormat::Yuv444p] {
        let anchor = image(format, 5, 3, &Y, 9, 128);
        let roi = LumaRect {
            x: 1,
            y: 1,
            width: 4,
            height: 2,
        };
        let plan = LumaDeltaPlan::prepare(format, 5, 3, roi, RowSelection::Even, 4).unwrap();
        for step in [0, 1, 2, 10] {
            let candidate = Y.map(|v| v.saturating_add(step));
            let mut frame = image(format, 5, 3, &candidate, 3, 255);
            let d = plan.measure(&anchor, &frame, Progressive).unwrap();
            let expected: u64 = (11..15)
                .map(|i| u64::from(Y[i].abs_diff(candidate[i])))
                .sum();
            assert_eq!((d.raw_sad, d.count), (expected, 4));
            assert_eq!(
                plan.measure(&frame, &anchor, Progressive).unwrap().raw_sad,
                expected
            );
            range(&mut frame, ColorRange::Full);
            assert!(plan.measure(&anchor, &frame, Progressive).is_err());
        }
        assert!(LumaDeltaPlan::prepare(format, 5, 3, roi, RowSelection::Even, 3).is_err());
    }
}

#[test]
fn impulse_changes_only_complete_windows() {
    let base = image(F, 16, 16, &[0; 256], 0, 128);
    let plan = LumaSsim7::prepare(F, 16, 16, 100).unwrap();
    let error = |index: usize| {
        let mut samples = [0; 256];
        samples[index] = 255;
        let frame = image(F, 16, 16, &samples, 7, 255);
        1.0 - plan.measure(&base, &frame, Progressive).unwrap().mean_ssim
    };
    close(error(136), 49.0 * error(0), 1e-12);
}
