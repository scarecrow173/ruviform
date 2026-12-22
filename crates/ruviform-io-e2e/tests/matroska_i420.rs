//! End-to-end tests over genuinely carried uncompressed I420; no direct
//! frame injection, RGB conversion, or inferred presentation timestamps.
use std::sync::atomic::{AtomicBool, Ordering};

use ruviform_io_symphonia::{
    MatroskaI420, MatroskaI420Error, MatroskaI420Limits, MatroskaI420Step,
    matroska_i420_video_tracks, open_matroska_i420,
};
use ruviform_media_core::{TimeBase, TimestampProvenance};
use ruviform_media_io::ErrorKind;
use ruviform_video_core::{
    ColorPrimaries, ColorRange, MatrixCoefficients, PixelFormat, TransferCharacteristics,
    VideoFrame, VideoPictureOrigin,
};
use ruviform_video_proc::{LumaDeltaPlan, LumaRect, RowSelection, ScanLayout};

#[path = "matroska_i420/fixture.rs"]
mod wire;
use wire::{Spec, fixture, other_group, simple};

const FIRST: [u8; 6] = [20, 20, 230, 230, 41, 199];
const SECOND: [u8; 6] = [230, 230, 20, 20, 41, 199];
const SELECTED: u32 = 2;

fn pair(spec: &Spec, first: &[u8], second: &[u8]) -> Vec<u8> {
    fixture(
        spec,
        [
            other_group(),
            simple(2, 0, 0x80, first),
            simple(2, 40, 0x80, second),
        ],
    )
}

fn read_all(reader: &mut MatroskaI420<'_>) -> Result<Vec<VideoFrame>, MatroskaI420Error> {
    let mut frames = Vec::new();
    loop {
        match reader.step()? {
            MatroskaI420Step::Frame(frame) => frames.push(frame),
            MatroskaI420Step::Progress => {}
            MatroskaI420Step::End => return Ok(frames),
            _ => panic!("unrecognized step in scoped reader"),
        }
    }
}

#[test]
fn matroska_i420_reads_source_planes_and_pts() {
    let file = pair(&Spec::default(), &FIRST, &SECOND);
    let cancel = AtomicBool::new(false);
    let mut source =
        open_matroska_i420(&file, SELECTED, MatroskaI420Limits::default(), &cancel).unwrap();
    assert_eq!(source.track().track_number, 2);
    assert_eq!(source.track().track_uid, 92);
    assert_eq!(source.track().timestamp_scale_ns, 1_000_000);
    assert_eq!(source.track().default_duration_ns, Some(40_000_000));
    assert_eq!((source.track().width, source.track().height), (2, 2));
    let frames = read_all(&mut source).unwrap();
    assert_eq!(frames.len(), 2);
    for (frame, expected, ns) in [(&frames[0], FIRST, 0), (&frames[1], SECOND, 40_000_000)] {
        assert_eq!(frame.format(), PixelFormat::Yuv420p);
        assert_eq!(
            (frame.width(), frame.height(), frame.plane_count()),
            (2, 2, 3)
        );
        assert_eq!(frame.plane(0).unwrap().data(), &expected[..4]);
        assert_eq!(frame.plane(1).unwrap().data(), &expected[4..5]);
        assert_eq!(frame.plane(2).unwrap().data(), &expected[5..6]);
        assert_eq!(frame.color(), source.track().color);
        assert_eq!(frame.color().range, ColorRange::Full);
        assert_eq!(frame.color().matrix, MatrixCoefficients::Bt709);
        assert_eq!(frame.color().primaries, ColorPrimaries::Bt709);
        assert_eq!(frame.color().transfer, TransferCharacteristics::Bt709);
        assert_eq!(frame.pts().base(), TimeBase::new(1, 1_000_000_000).unwrap());
        assert_eq!(frame.pts().value(), ns);
        let observation = frame.presentation_observation().unwrap();
        assert_eq!(observation.timestamp.time, frame.pts());
        assert_eq!(
            observation.timestamp.provenance,
            TimestampProvenance::Derived
        );
        assert_eq!(observation.origin, VideoPictureOrigin::Decoded);
        assert!(
            frame.duration().is_none(),
            "track default is not a carried block duration"
        );
    }
    assert!(matches!(source.step(), Ok(MatroskaI420Step::End)));
}

#[test]
fn matroska_i420_luma_oracle() {
    let plan = LumaDeltaPlan::prepare(
        PixelFormat::Yuv420p,
        2,
        2,
        LumaRect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        },
        RowSelection::All,
        4,
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    let limited_a = [16, 16, 235, 235, 100, 200];
    let limited_b = [0, 15, 236, 255, 100, 200];
    let chroma = [20, 20, 230, 230, 250, 3];
    for (range, a, b, raw, clipped, denominator) in [
        (2, FIRST, SECOND, 840, 840, 1020),
        (1, limited_a, limited_b, 38, 0, 876),
        (2, FIRST, chroma, 0, 0, 1020),
    ] {
        let file = pair(
            &Spec {
                range: Some(range),
                ..Spec::default()
            },
            &a,
            &b,
        );
        let mut source =
            open_matroska_i420(&file, SELECTED, MatroskaI420Limits::default(), &cancel).unwrap();
        let frames = read_all(&mut source).unwrap();
        let delta = plan
            .measure(&frames[0], &frames[1], ScanLayout::Progressive)
            .unwrap();
        assert_eq!(
            (delta.raw_sad, delta.clipped_sad, delta.denominator),
            (raw, clipped, denominator)
        );
        assert_eq!(delta.anchor_pts.value(), 0);
        assert_eq!(delta.current_pts.value(), 40_000_000);
    }
}

fn assert_media_err<T>(result: Result<T, MatroskaI420Error>, kind: ErrorKind) {
    match result {
        Err(MatroskaI420Error::Media(error)) => assert_eq!(error.kind(), kind, "{error}"),
        Err(error) => panic!("expected media error, got {error}"),
        Ok(_) => panic!("malformed or unsupported input was accepted"),
    }
}

#[test]
fn matroska_i420_rejects_missing_or_unsupported_track_declarations() {
    let cancel = AtomicBool::new(false);
    let limits = MatroskaI420Limits::default();
    for spec in [
        Spec {
            range: None,
            ..Spec::default()
        },
        Spec {
            range: Some(0),
            ..Spec::default()
        },
        Spec {
            primaries: Some(2),
            ..Spec::default()
        },
        Spec {
            progressive: None,
            ..Spec::default()
        },
        Spec {
            progressive: Some(1),
            ..Spec::default()
        },
        Spec {
            fourcc: *b"YV12",
            ..Spec::default()
        },
        Spec {
            width: 3,
            ..Spec::default()
        },
        Spec {
            codec_delay: Some(5),
            ..Spec::default()
        },
    ] {
        let file = pair(&spec, &FIRST, &SECOND);
        assert_media_err(
            open_matroska_i420(&file, SELECTED, limits, &cancel),
            ErrorKind::Unsupported,
        );
    }

    let file = pair(&Spec::default(), &FIRST, &SECOND);
    assert_media_err(
        open_matroska_i420(&file, 19, limits, &cancel),
        ErrorKind::InvalidValue,
    );
    assert_media_err(
        open_matroska_i420(&file[..file.len() - 1], SELECTED, limits, &cancel),
        ErrorKind::UnexpectedEos,
    );
}

#[test]
fn matroska_i420_rejects_bad_color_layout_and_time() {
    let cancel = AtomicBool::new(false);
    let limits = MatroskaI420Limits::default();
    let mut unknown_cluster = pair(&Spec::default(), &FIRST, &SECOND);
    let cluster = unknown_cluster
        .windows(4)
        .position(|w| w == [0x1f, 0x43, 0xb6, 0x75])
        .unwrap();
    // The independent fixture encodes this small Cluster with a one-byte size.
    unknown_cluster[cluster + 4] = 0xff;
    let mut source = open_matroska_i420(&unknown_cluster, SELECTED, limits, &cancel).unwrap();
    assert_media_err(source.step(), ErrorKind::Unsupported);
    assert!(matches!(source.step(), Err(MatroskaI420Error::Stopped)));

    for (spec, blocks, kind) in [
        (
            Spec::default(),
            vec![simple(2, 0, 0x80, &FIRST[..5])],
            ErrorKind::InvalidData,
        ),
        (
            Spec::default(),
            vec![simple(2, 0, 0x80, &[0; 7])],
            ErrorKind::InvalidData,
        ),
        (
            Spec::default(),
            vec![simple(2, 0, 0x82, &FIRST)],
            ErrorKind::Unsupported,
        ),
        (
            Spec::default(),
            vec![simple(2, 0, 0x88, &FIRST)],
            ErrorKind::Unsupported,
        ),
        (
            Spec::default(),
            vec![simple(3, 0, 0x80, &FIRST)],
            ErrorKind::InvalidData,
        ),
        (
            Spec::default(),
            vec![wire::block_group(2, &FIRST)],
            ErrorKind::Unsupported,
        ),
        (
            Spec {
                cluster_time: None,
                ..Spec::default()
            },
            vec![simple(2, 0, 0x80, &FIRST)],
            ErrorKind::InvalidData,
        ),
        (
            Spec::default(),
            vec![simple(2, 20, 0x80, &FIRST), simple(2, 20, 0x80, &SECOND)],
            ErrorKind::InvalidData,
        ),
        (
            Spec::default(),
            vec![simple(2, 20, 0x80, &FIRST), simple(2, 19, 0x80, &SECOND)],
            ErrorKind::InvalidData,
        ),
        (
            Spec {
                cluster_time: Some(u64::MAX),
                ..Spec::default()
            },
            vec![simple(2, 0, 0x80, &FIRST)],
            ErrorKind::TimeOverflow,
        ),
    ] {
        let file = fixture(&spec, blocks);
        let mut source = open_matroska_i420(&file, SELECTED, limits, &cancel).unwrap();
        assert_media_err(read_all(&mut source), kind);
        assert!(matches!(source.step(), Err(MatroskaI420Error::Stopped)));
    }
}

#[test]
fn matroska_i420_keeps_gaps_and_signed_block_offsets_without_inference() {
    let mut spec = Spec {
        scale: None,
        cluster_time: Some(20),
        ..Spec::default()
    };
    let file = fixture(
        &spec,
        [simple(2, -20, 0x80, &FIRST), simple(2, 60, 0x80, &SECOND)],
    );
    let cancel = AtomicBool::new(false);
    let limits = MatroskaI420Limits::default();
    let mut source = open_matroska_i420(&file, SELECTED, limits, &cancel).unwrap();
    let frames = read_all(&mut source).unwrap();
    assert_eq!(
        frames
            .iter()
            .map(|frame| frame.pts().value())
            .collect::<Vec<_>>(),
        [0, 80_000_000]
    );
    spec.scale = Some(0);
    let file = pair(&spec, &FIRST, &SECOND);
    assert_media_err(
        open_matroska_i420(&file, SELECTED, limits, &cancel),
        ErrorKind::InvalidData,
    );
}

#[test]
fn matroska_i420_budget_and_cancel_are_not_eof() {
    let cancel = AtomicBool::new(true);
    let file = pair(&Spec::default(), &FIRST, &SECOND);
    let mut limits = MatroskaI420Limits::default();
    assert!(matches!(
        open_matroska_i420(&file, SELECTED, limits, &cancel),
        Err(MatroskaI420Error::Cancelled)
    ));
    cancel.store(false, Ordering::Release);
    limits.max_input_bytes = file.len() - 1;
    assert!(matches!(
        open_matroska_i420(&file, SELECTED, limits, &cancel),
        Err(MatroskaI420Error::Limit("input bytes"))
    ));
    limits = MatroskaI420Limits::default();
    limits.max_elements = 2;
    assert!(matches!(
        open_matroska_i420(&file, SELECTED, limits, &cancel),
        Err(MatroskaI420Error::Limit("EBML headers"))
    ));
    limits = MatroskaI420Limits::default();
    limits.max_frame_bytes = 5;
    assert!(matches!(
        open_matroska_i420(&file, SELECTED, limits, &cancel),
        Err(MatroskaI420Error::Limit("frame bytes"))
    ));

    limits = MatroskaI420Limits::default();
    limits.max_steps = 4;
    let mut source = open_matroska_i420(&file, SELECTED, limits, &cancel).unwrap();
    for _ in 0..3 {
        assert!(matches!(source.step(), Ok(MatroskaI420Step::Progress)));
    }
    assert!(matches!(source.step(), Ok(MatroskaI420Step::Frame(_))));
    assert!(matches!(
        source.step(),
        Err(MatroskaI420Error::Limit("step count"))
    ));
    assert!(matches!(source.step(), Err(MatroskaI420Error::Stopped)));

    let mut source =
        open_matroska_i420(&file, SELECTED, MatroskaI420Limits::default(), &cancel).unwrap();
    for _ in 0..3 {
        assert!(matches!(source.step(), Ok(MatroskaI420Step::Progress)));
    }
    assert!(matches!(source.step(), Ok(MatroskaI420Step::Frame(_))));
    cancel.store(true, Ordering::Release);
    assert!(matches!(source.step(), Err(MatroskaI420Error::Cancelled)));
    assert!(matches!(source.step(), Err(MatroskaI420Error::Stopped)));
}

#[test]
fn inventory_preserves_wire_video_ordinals_independent_of_decodability() {
    let spec = Spec::default();
    let file = wire::with_entries(
        &spec,
        [
            wire::declared_track(Some(7), Some(701), Some(1), b"V_VP9"),
            wire::declared_track(Some(3), Some(301), Some(2), b"A_PCM/INT/LIT"),
            wire::track(2, 201, &spec),
        ],
        [
            simple(7, 0, 0x80, &[9]),
            simple(3, 0, 0x80, &[11, 12]),
            simple(2, 40, 0x80, &FIRST),
            simple(2, 80, 0x80, &SECOND),
        ],
    );
    let cancel = AtomicBool::new(false);
    let limits = MatroskaI420Limits::default();
    let rows = matroska_i420_video_tracks(&file, limits, &cancel).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.track_number, r.track_uid))
            .collect::<Vec<_>>(),
        [(7, 701), (2, 201)]
    );
    assert_media_err(
        open_matroska_i420(&file, rows[0].track_number, limits, &cancel),
        ErrorKind::Unsupported,
    );
    let mut decoder = open_matroska_i420(&file, rows[1].track_number, limits, &cancel).unwrap();
    assert_eq!(decoder.track().track_uid, rows[1].track_uid);
    let frames = read_all(&mut decoder).unwrap();
    assert_eq!(frames.len(), 2);
    for (frame, bytes, source_ns) in [
        (&frames[0], FIRST, 40_000_000),
        (&frames[1], SECOND, 80_000_000),
    ] {
        assert_eq!(frame.plane(0).unwrap().data(), &bytes[..4]);
        assert_eq!(frame.pts().value(), source_ns);
    }
}

#[test]
fn inventory_rejects_incomplete_ambiguous_and_over_budget_input_without_rows() {
    let spec = Spec::default();
    let limits = MatroskaI420Limits::default();
    let cancel = AtomicBool::new(false);
    for (number, uid, kind) in [
        (None, Some(301), Some(2)),
        (Some(0), Some(301), Some(2)),
        (Some(3), None, Some(2)),
        (Some(3), Some(0), Some(2)),
        (Some(7), Some(301), Some(2)),
        (Some(3), Some(701), Some(2)),
        (Some(3), Some(301), None),
        (Some(3), Some(301), Some(0)),
        (Some(3), Some(301), Some(99)),
    ] {
        let bytes = wire::with_entries(
            &spec,
            [
                wire::track(7, 701, &spec),
                wire::declared_track(number, uid, kind, b"A_PCM/INT/LIT"),
            ],
            [],
        );
        assert_media_err(
            matroska_i420_video_tracks(&bytes, limits, &cancel),
            ErrorKind::InvalidData,
        );
    }
    let bytes = pair(&spec, &FIRST, &SECOND);
    assert!(matroska_i420_video_tracks(&bytes[..bytes.len() - 1], limits, &cancel).is_err());
    let mut constrained = limits;
    constrained.max_input_bytes = bytes.len() - 1;
    assert!(matches!(
        matroska_i420_video_tracks(&bytes, constrained, &cancel),
        Err(MatroskaI420Error::Limit("input bytes"))
    ));
    constrained = limits;
    constrained.max_elements = 10;
    assert!(matches!(
        matroska_i420_video_tracks(&bytes, constrained, &cancel),
        Err(MatroskaI420Error::Limit("EBML headers"))
    ));
    let oversized = wire::with_entries(
        &spec,
        [wire::declared_track(
            Some(1),
            Some(1),
            Some(1),
            &vec![0; 2 * 1024 * 1024],
        )],
        [],
    );
    assert!(matches!(
        matroska_i420_video_tracks(&oversized, limits, &cancel),
        Err(MatroskaI420Error::Limit("metadata"))
    ));
    cancel.store(true, Ordering::Release);
    assert!(matches!(
        matroska_i420_video_tracks(&bytes, limits, &cancel),
        Err(MatroskaI420Error::Cancelled)
    ));
}
