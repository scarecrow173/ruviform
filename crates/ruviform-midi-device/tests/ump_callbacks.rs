//! Aligned UMP input and send conversion. Not an OS loopback test.
use ruviform_audio_core::device::DeviceError;
use ruviform_media_core::{MidiEvent, MidiKind, UmpDecoder};
use ruviform_midi_device::ump::{PortDecoder, Record, encode_immediate};

const FILL: Record = Record::JrTimestamp(0xdead);

fn voice(record: Record) -> MidiEvent {
    let Record::Event(event) = record else {
        panic!("expected channel voice")
    };
    event
}

#[test]
fn counts_message_skips_separately_from_drops_and_resets_dialect() {
    let mut port = PortDecoder::default();
    let mut out = [FILL; 8];
    let words = [
        0x0020_1234,
        0x2090_3c40,
        0x4191_3d00,
        0xabcd_0000,
        0x4090_3c00,
        0xffff_0000,
        0x4292_3e00,
    ];
    let stats = port.decode_callback(&words, &mut out);
    assert_eq!(
        (stats.written, stats.midi.unsupported, stats.midi.dropped),
        (3, 2, 0)
    );
    assert_eq!(out[0], Record::JrTimestamp(0x1234));
    let a = voice(out[1]);
    let b = voice(out[2]);
    assert_eq!((a.group.get(), b.group.get()), (0, 1));
    assert!(matches!(
        a.kind,
        MidiKind::NoteOn {
            velocity: 2_164_392_967,
            ..
        }
    ));
    assert!(matches!(
        b.kind,
        MidiKind::NoteOn {
            velocity: 0xabcd_abcd,
            ..
        }
    ));
    assert_eq!(encode_immediate(&b).unwrap(), words[2..4]);
    let conflicting = &words[4..6];
    assert_eq!(
        port.decode_callback(conflicting, &mut out).midi.unsupported,
        1
    );
    let mut other = PortDecoder::default();
    assert_eq!(other.decode_callback(conflicting, &mut out).written, 1);
    port.reset();
    assert_eq!(port.decode_callback(conflicting, &mut out).written, 1);
    assert_eq!(
        port.decode_callback(&[0x42e2_0000, 0x8192_3456], &mut out)
            .written,
        1
    );
    assert_eq!(
        encode_immediate(&voice(out[0])).unwrap(),
        [0x42e2_0000, 0x8192_3456]
    );
}

#[test]
fn seventh_event_does_not_split_the_eighth_messages_attribute() {
    let mut words = [0x2090_3c40; 9];
    words[7..].copy_from_slice(&[0x4191_3d03, 0xabcd_0022]);
    let old = UmpDecoder::new().decode_packet(&words);
    assert_eq!((old.event_count, old.skipped), (7, 1));
    for capacity in [7, 8, 9, 10] {
        let mut out = [FILL; 10];
        let stats = PortDecoder::default().decode_callback(&words, &mut out[..capacity]);
        assert_eq!(stats.midi.unsupported, 0);
        if capacity < 9 {
            assert_eq!((stats.written, stats.midi.dropped), (7, 2));
            assert_eq!(&out[7..], &[FILL; 3]);
        } else {
            assert_eq!((stats.written, stats.midi.dropped), (9, 0));
            let attr = voice(out[7]);
            assert!(matches!(
                attr.kind,
                MidiKind::NoteAttribute {
                    attribute_type: 3,
                    data: 34,
                    ..
                }
            ));
            assert!(matches!(
                encode_immediate(&attr),
                Err(DeviceError::Unsupported)
            ));
            assert_eq!(
                encode_immediate(&voice(out[8])).unwrap(),
                [0x4191_3d00, 0xabcd_0000]
            );
        }
    }
    for n in [7, 8, 9, 16, 17] {
        let mut out = [FILL; 17];
        let stats = PortDecoder::default().decode_callback(&[0x2090_3c40; 17][..n], &mut out);
        assert_eq!(
            (stats.written, stats.midi.unsupported, stats.midi.dropped),
            (n, 0, 0)
        );
    }
}

#[test]
fn message_aligned_splits_preserve_every_timestamp_and_skip() {
    let words = [
        0x0020_0001,
        0x4090_3c03,
        0xabcd_0022,
        0x0020_0002,
        0x4090_3d03,
        0xabcd_0022,
        0,
        0xb000_0000,
        1,
        2,
        0xd000_0000,
        1,
        2,
        3,
    ];
    let mut expected = [FILL; 6];
    let stats = PortDecoder::default().decode_callback(&words, &mut expected);
    assert_eq!(
        (stats.written, stats.utility, stats.midi.unsupported),
        (6, 1, 2)
    );
    assert_eq!(
        (expected[0], expected[3]),
        (Record::JrTimestamp(1), Record::JrTimestamp(2))
    );
    for mask in 0..64 {
        let mut port = PortDecoder::default();
        let mut actual = [FILL; 6];
        let (mut begin, mut used, mut utility, mut skipped) = (0, 0, 0, 0);
        for (i, end) in [1, 3, 4, 6, 7, 10, 14].into_iter().enumerate() {
            if end != words.len() && mask & (1 << i) == 0 {
                continue;
            }
            let result = port.decode_callback(&words[begin..end], &mut actual[used..]);
            used += result.written;
            utility += result.utility;
            skipped += result.midi.unsupported;
            assert_eq!((result.midi.dropped, result.lost_timestamps), (0, 0));
            begin = end;
        }
        assert_eq!((used, utility, skipped), (6, 1, 2));
        assert_eq!(actual, expected);
    }
    let lost = PortDecoder::default().decode_callback(&words, &mut []);
    assert_eq!(
        (
            lost.lost_timestamps,
            lost.midi.dropped,
            lost.midi.unsupported
        ),
        (2, 4, 2)
    );
}
