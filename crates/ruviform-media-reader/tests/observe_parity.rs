//! The same non-silent stereo PCM, as RIFF and independent two-block FLAC.
// FFmpeg 7.1.6: -f s16le -ar 48000 -ac 2 -i pipe:0 -frame_size 16
// -c:a flac -bitexact -map_metadata -1. Retain STREAMINFO and audio only.
use ruviform_media_io::{DecodeMode, Demuxer, Frame};
use ruviform_media_reader::{AudioPump, AudioStep, PumpLimits, SourceReader};
use std::{io::Cursor, sync::atomic::AtomicBool};

const FLAC: &[u8] = &[
    102, 76, 97, 67, 128, 0, 0, 34, 0, 16, 0, 16, 0, 0, 23, 0, 0, 75, 11, 184, 2, 240, 0, 0, 0, 23,
    229, 152, 147, 123, 179, 151, 183, 198, 59, 37, 26, 159, 95, 184, 250, 240, 255, 248, 106, 24,
    0, 15, 168, 2, 248, 0, 249, 1, 250, 2, 251, 3, 252, 4, 253, 5, 254, 6, 255, 7, 0, 8, 1, 9, 2,
    10, 3, 11, 4, 12, 5, 13, 6, 14, 7, 15, 2, 127, 255, 127, 156, 127, 57, 126, 214, 126, 115, 126,
    16, 125, 173, 125, 74, 124, 231, 124, 132, 124, 33, 123, 190, 123, 91, 122, 248, 122, 149, 122,
    50, 47, 33, 255, 248, 106, 24, 1, 6, 130, 20, 8, 16, 9, 17, 0, 62, 40, 243, 158, 242, 216, 0,
    124, 116, 249,
];

fn pcm(i: i16) -> [i16; 2] {
    [257 * i - 2048, 32767 - 99 * i]
}

fn wav() -> Vec<u8> {
    let mut bytes=b"RIFF\x80\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\x5c\0\0\0".to_vec();
    for sample in (0..23).flat_map(pcm) {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

fn verify(input: &[u8], mode: DecodeMode, shift: u32, blocks: &[i16]) {
    let open = || ruviform_io_symphonia::open_demuxer(Cursor::new(input.to_vec())).unwrap();
    let original = open();
    let id = original.streams()[0].stream.id;
    let mut reference = SourceReader::open(Box::new(original), id, mode).unwrap();
    let limits = PumpLimits {
        max_packet_bytes: 92,
        max_pcm_payload_bytes: 23 * 2 * 8,
        max_packets_without_output: 1,
    };
    let mut pump = AudioPump::open(Box::new(open()), id, mode, 7, limits).unwrap();
    let cancel = AtomicBool::new(false);
    let mut start = 0;
    for &count in blocks {
        assert!(matches!(
            pump.step(7, &cancel).unwrap(),
            AudioStep::Progress
        ));
        let AudioStep::Frame {
            stream_id,
            generation,
            frame,
        } = pump.step(7, &cancel).unwrap()
        else {
            panic!("missing decoded block")
        };
        assert_eq!((stream_id, generation), (id, 7));
        let expected = reference.next_frame().unwrap().unwrap();
        let end = start + count;
        match (frame, expected, mode) {
            (Frame::NativeAudio(a), Frame::NativeAudio(b), DecodeMode::Native) => {
                assert_eq!(a.pts(), b.pts());
                assert_eq!(a.pts().ticks, i64::from(start));
                assert_eq!(a.format(), b.format());
                assert_eq!(a.transforms(), b.transforms());
                let samples = (start..end)
                    .flat_map(pcm)
                    .map(|s| f64::from(i32::from(s) << shift))
                    .collect::<Vec<_>>();
                assert_eq!(a.samples(), samples);
                assert_eq!(a.samples(), b.samples());
            }
            (Frame::Audio(a), Frame::Audio(b), DecodeMode::Canonical) => {
                assert_eq!(a.pts(), b.pts());
                assert_eq!(a.pts().time.value(), i64::from(start));
                assert_eq!(a.duration(), b.duration());
                assert_eq!(a.buffer().data(), b.buffer().data());
                for channel in 0..2 {
                    let samples = (start..end)
                        .map(|i| f32::from(pcm(i)[channel]) / 32768.)
                        .collect::<Vec<_>>();
                    assert_eq!(a.buffer().channel(channel).unwrap(), samples);
                }
            }
            _ => panic!("changed decode mode"),
        }
        start = end;
    }
    assert!(reference.next_frame().unwrap().is_none());
    assert!(matches!(
        pump.step(7, &cancel).unwrap(),
        AudioStep::Progress
    ));
    let AudioStep::End(totals) = pump.step(7, &cancel).unwrap() else {
        panic!("missing EOF")
    };
    assert_eq!(
        (totals.selected, totals.skipped, totals.frames),
        (blocks.len() as u64, 0, 23)
    );
}

#[test]
fn non_silent_wave_and_flac_agree_with_source_reader_and_original_pcm() {
    for mode in [DecodeMode::Native, DecodeMode::Canonical] {
        verify(&wav(), mode, 0, &[23]);
        // The native Symphonia FLAC buffer is left-aligned in an i32.
        verify(FLAC, mode, 16, &[16, 7]);
    }
}
