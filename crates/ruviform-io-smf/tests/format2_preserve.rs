//! Independent hand-encoded #1344 vectors and budget boundaries.
use ruviform_io_smf::{
    ChunkData, ErrorKind, EventKind, Limit, Mode, Score, SmfLimits, encode_edited, encode_smf,
    parse_smf,
};

const EXACT: SmfLimits = SmfLimits {
    input_bytes: 86,
    chunks: 4,
    tracks: 2,
    events: 9,
    payload_bytes: 3,
    output_bytes: 87,
};
const ROOM: SmfLimits = SmfLimits {
    input_bytes: 512,
    output_bytes: 512,
    ..EXACT
};

const FILE:&[u8;86]=b"MThd\0\0\0\x07\0\x02\0\x02\xe3\x50\x55\
    MTrk\0\0\0\x13\0\xff\x51\x03\x07\xa1\x20\0\x90\x3c\x40\x81\0\x3c\0\0\xff\x2f\0\
    Skip\0\0\0\x03\x0a\xbc\xde\
    MTrk\0\0\0\x19\0\xff\x51\x03\x09\x27\xc0\0\xc1\x05\0\xff\x7e\x02AB\0\xf0\x02\x01\xf7\0\xff\x2f\0";

fn events<'a>(score: &Score<'a>) -> Vec<(usize, usize, i64, EventKind<'a>)> {
    let mut v = vec![];
    for c in &score.chunks {
        if let ChunkData::Track(list) = &c.data {
            v.extend(
                list.iter()
                    .map(|e| (e.track, e.ordinal, e.absolute_tick, e.kind)),
            );
        }
    }
    v
}

#[test]
fn absolute_ranges_and_canonical_byte_delta_are_independent() {
    for high in [0xe8, 0xe7, 0xe3, 0xe2] {
        let mut raw = *FILE;
        raw[12] = high;
        let doc = parse_smf(&raw, EXACT).unwrap();
        let score = doc.score();
        assert_eq!(score.extension, [0x55]);
        assert_eq!(score.division.to_raw(), u16::from_be_bytes([high, 80]));
        assert_eq!(
            score
                .chunks
                .iter()
                .map(|c| c.source_range.clone())
                .collect::<Vec<_>>(),
            [15..42, 42..53, 53..86]
        );
        assert_eq!(
            score.chunks[1].data,
            ChunkData::Opaque {
                id: *b"Skip",
                payload: &[10, 188, 222]
            }
        );
        for (i, ranges, ticks) in [
            (
                0,
                &[23..30, 30..34, 34..38, 38..42][..],
                &[0, 0, 128, 128][..],
            ),
            (
                2,
                &[61..68, 68..71, 71..77, 77..82, 82..86][..],
                &[0; 5][..],
            ),
        ] {
            let ChunkData::Track(tr) = &score.chunks[i].data else {
                panic!("expected track")
            };
            assert_eq!(tr.len(), ticks.len());
            for (j, e) in tr.iter().enumerate() {
                assert_eq!((e.track, e.ordinal, e.absolute_tick), (i / 2, j, ticks[j]));
                assert_eq!(e.source_range, ranges[j]);
            }
        }
        let ev = events(score);
        assert_eq!(
            ev[0].3,
            EventKind::Meta {
                tag: 81,
                payload: &[7, 161, 32]
            }
        );
        assert_eq!(
            ev[2].3,
            EventKind::Channel {
                status: 144,
                data: &[60, 0]
            }
        );
        assert_eq!(
            ev[4].3,
            EventKind::Meta {
                tag: 81,
                payload: &[9, 39, 192]
            }
        );
        assert_eq!(
            ev[5].3,
            EventKind::Channel {
                status: 193,
                data: &[5]
            }
        );
        assert_eq!(
            ev[6].3,
            EventKind::Meta {
                tag: 126,
                payload: b"AB"
            }
        );
        assert_eq!(
            ev[7].3,
            EventKind::SysEx {
                status: 240,
                payload: &[1, 247]
            }
        );
        assert_eq!(encode_smf(&doc, Mode::Original, EXACT).unwrap(), raw);
        let mut expected = raw.to_vec();
        expected[22] = 20;
        expected.insert(36, 144);
        let actual = encode_smf(&doc, Mode::Canonical, EXACT).unwrap();
        assert_eq!(actual, expected);
        let reparsed = parse_smf(&actual, ROOM).unwrap();
        assert_eq!(events(reparsed.score()), ev);
        assert_eq!(
            encode_smf(&reparsed, Mode::Canonical, ROOM).unwrap(),
            expected
        );
    }
}

#[test]
fn each_budget_is_independent_and_inclusive() {
    let doc = parse_smf(FILE, EXACT).unwrap();
    for (limits, which) in [
        (
            SmfLimits {
                input_bytes: 85,
                ..EXACT
            },
            Limit::Input,
        ),
        (SmfLimits { chunks: 3, ..EXACT }, Limit::Chunks),
        (SmfLimits { tracks: 1, ..EXACT }, Limit::Tracks),
        (SmfLimits { events: 8, ..EXACT }, Limit::Events),
        (
            SmfLimits {
                payload_bytes: 2,
                ..EXACT
            },
            Limit::Payload,
        ),
    ] {
        let kind = ErrorKind::Limit(which);
        assert_eq!(parse_smf(FILE, limits).unwrap_err().kind, kind);
        for mode in [Mode::Original, Mode::Canonical] {
            assert_eq!(encode_smf(&doc, mode, limits).unwrap_err().kind, kind);
        }
    }
    for (mode, output_bytes) in [(Mode::Original, 85), (Mode::Canonical, 86)] {
        assert_eq!(
            encode_smf(
                &doc,
                mode,
                SmfLimits {
                    output_bytes,
                    ..EXACT
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Limit(Limit::Output)
        );
    }
}

#[test]
fn each_truncated_prefix_and_status_error_is_local() {
    for end in 0..FILE.len() {
        assert!(parse_smf(&FILE[..end], EXACT).is_err());
    }
    for (at, bytes, offset, track) in [
        (69, &[1u8][..], 69, 1),
        (34, &[0x81, 128, 128, 128][..], 37, 0),
        (33, &[128][..], 33, 0),
    ] {
        let mut raw = *FILE;
        raw[at..at + bytes.len()].copy_from_slice(bytes);
        let error = parse_smf(&raw, EXACT).unwrap_err();
        assert_eq!(
            (error.kind, error.offset, error.track),
            (ErrorKind::Malformed, offset, Some(track))
        );
    }
    let truncated = parse_smf(&FILE[..85], EXACT).unwrap_err();
    assert_eq!((truncated.offset, truncated.track), (85, Some(1)));
    let mut wrong = *FILE;
    wrong[11] = 1;
    assert_eq!(
        parse_smf(&wrong, EXACT).unwrap_err().kind,
        ErrorKind::Malformed
    );
}

fn one(body: &[u8]) -> Vec<u8> {
    let mut file = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    file.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    file.extend_from_slice(body);
    file
}

#[test]
fn ppqn_running_and_shortest_vlq() {
    let mut file = one(b"\x80\0\xd0\x07\0\x08\0\xf7\0\0\xff\x2f\0");
    let doc = parse_smf(&file, ROOM).unwrap();
    assert!(doc.score().division.ppqn().is_some());
    assert_eq!(
        encode_smf(&doc, Mode::Canonical, ROOM).unwrap(),
        one(b"\0\xd0\x07\0\xd0\x08\0\xf7\0\0\xff\x2f\0")
    );
    file[9] = 1;
    file[11] = 2;
    file.extend_from_slice(b"MTrk\0\0\0\x04\0\xff\x2f\0");
    let two = parse_smf(&file, ROOM).unwrap();
    assert_eq!(two.score().format, 1);
    assert_eq!(events(two.score()).last().unwrap().0, 1);
    assert_eq!(encode_smf(&two, Mode::Original, ROOM).unwrap(), file);
}

#[test]
fn end_marker_and_running_are_track_local() {
    for body in [
        &b"\0\x7f\0\xff\x2f\0"[..],
        b"\0\xc0\x01\0\xf7\0\0\x02\0\xff\x2f\0",
        b"\0\xc0\x01\0\xf0\0\0\x02\0\xff\x2f\0",
        b"\0\xc0\x01\0\xff\x01\0\0\x02\0\xff\x2f\0",
        b"\0\xc0\x01",
        b"\0\xff\x2f\0\0\xff\x2f\0",
        b"\0\xff\x2f\x01\0",
        b"\0\xff\x2f\x80\0",
        b"\0\xff\x01\x80\x80\x80\x80",
    ] {
        assert_eq!(
            parse_smf(&one(body), ROOM).unwrap_err().kind,
            ErrorKind::Malformed
        );
    }
    let mut file = *FILE;
    file[62] = 64;
    assert_eq!(parse_smf(&file, ROOM).unwrap_err().track, Some(1));
}

#[test]
fn edited_tracks_reject_regression_and_unrepresentable_delta() {
    for (tick, why) in [
        (127, ErrorKind::Malformed),
        (0x1000_0080, ErrorKind::Overflow),
    ] {
        let mut score = parse_smf(FILE, EXACT).unwrap().into_editable();
        let ChunkData::Track(track) = &mut score.chunks[0].data else {
            panic!("expected track")
        };
        track[3].absolute_tick = tick;
        let err = encode_edited(&score, ROOM).unwrap_err();
        assert_eq!((err.kind, err.track), (why, Some(0)));
    }
}

#[test]
fn each_legal_vlq_width_roundtrips_and_noncanonical_is_preserved() {
    for (width, delta) in [
        (1, 0),
        (1, 127),
        (2, 128),
        (2, 16_383),
        (3, 16_384),
        (3, 2_097_151),
        (4, 2_097_152),
        (4, 268_435_455),
    ] {
        let base = one(b"\0\xff\x2f\0");
        let mut score = parse_smf(&base, ROOM).unwrap().into_editable();
        let ChunkData::Track(track) = &mut score.chunks[0].data else {
            panic!("expected track")
        };
        track[0].absolute_tick = delta;
        let file = encode_edited(&score, ROOM).unwrap();
        assert_eq!(file.len(), 25 + width);
        let reread = parse_smf(&file, ROOM).unwrap();
        assert_eq!(events(reread.score())[0].2, delta);
    }
    let long = one(b"\x80\0\xff\x01\x80\0\0\xff\x2f\0");
    let doc = parse_smf(&long, ROOM).unwrap();
    assert_eq!(encode_smf(&doc, Mode::Original, ROOM).unwrap(), long);
    assert_eq!(
        encode_smf(&doc, Mode::Canonical, ROOM).unwrap(),
        one(b"\0\xff\x01\0\0\xff\x2f\0")
    );
}
