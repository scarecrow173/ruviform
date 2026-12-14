//! Independent raw-word oracle for the Windows MIDI Services diagnostic pair.
//! A decoder success is NOT a substitute for exact bytes at the far end.

use ruviform_midi_device::ump::{PortDecoder, Record, encode_immediate};

#[cfg(windows)]
#[path = "wms.rs"]
mod wms;

// First two packets establish separate dialects on groups 3 and 5. The
// last conflicts with group 3. After closing the session, reverse the order
// of the competing dialects: without a fresh decoder this MUST fail.
const FIRST: [&[u32]; 4] = [
    &[0x2390_3c41],
    &[0x4591_3e00, 0xabcd_0000],
    &[0x45e1_0000, 0x8123_4567],
    &[0x4390_3c00, 0x1234_0000],
];
const REOPEN: [&[u32]; 4] = [
    &[0x4390_3c00, 0x1234_0000],
    &[0x2591_3e41],
    &[0x43e0_0000, 0x8123_4567],
    &[0x2390_3c41],
];

#[derive(Clone, Copy, Debug, Default)]
struct Observation {
    words: [u32; 4],
    count: u8,
    // MidiClock ticks from MessageReceived, never JR or a process Instant.
    timestamp: u64,
    // Monotonic observation in this process, independent of that clock.
    received_ns: u128,
}

#[derive(Default)]
struct Capture {
    packets: [Observation; 8],
    used: usize,
    dropped: u64,
}

impl Capture {
    fn push(&mut self, packet: Observation) {
        if let Some(slot) = self.packets.get_mut(self.used) {
            *slot = packet;
            self.used += 1;
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    fn verify(
        &self,
        expected: &[&[u32]; 4],
        sent_ns: [u128; 4],
        frequency: u64,
        decoder: &mut PortDecoder,
    ) -> Result<[u128; 4], &'static str> {
        if self.dropped != 0 || self.used != expected.len() {
            return Err("missing, duplicate or overflow");
        }
        if frequency == 0 {
            return Err("unknown clock frequency");
        }
        let mut delays = [0; 4];
        let mut previous = 0;
        for (i, want) in expected.iter().enumerate() {
            let packet = self.packets[i];
            let got = packet.words.get(..usize::from(packet.count));
            if got != Some(*want) {
                return Err("word count, precision, order or group changed");
            }
            if packet.timestamp == 0 || packet.timestamp < previous {
                return Err("missing or regressing MIDI timestamp");
            }
            previous = packet.timestamp;
            delays[i] = packet
                .received_ns
                .checked_sub(sent_ns[i])
                .ok_or("receive before send")?;
            let mut records = [Record::JrTimestamp(0); 2];
            let stats = decoder.decode_callback(got.unwrap(), &mut records);
            let conflict = i == 3;
            if stats.midi.dropped != 0
                || stats.midi.unsupported != u64::from(conflict)
                || stats.written != usize::from(!conflict)
            {
                return Err("decoder drop or wrong dialect state");
            }
            if !conflict && want.len() == 2 {
                let Record::Event(event) = records[0] else {
                    return Err("missing MIDI 2 event");
                };
                if encode_immediate(&event)
                    .as_ref()
                    .map(<[u32; 2]>::as_slice)
                    .ok()
                    != Some(*want)
                {
                    return Err("MT4 encode is not lossless");
                }
            }
        }
        Ok(delays)
    }
}

fn fixture(packets: &[&[u32]; 4]) -> Capture {
    let mut capture = Capture::default();
    for (i, packet) in packets.iter().enumerate() {
        let mut words = [0; 4];
        words[..packet.len()].copy_from_slice(packet);
        let index = u64::try_from(i).unwrap();
        capture.push(Observation {
            words,
            count: u8::try_from(packet.len()).unwrap(),
            timestamp: 10 + index / 2,
            received_ns: 100 + u128::from(index),
        });
    }
    capture
}

#[test]
fn roundtrip_oracle_requires_real_reopen_and_full_precision() {
    let mut decoder = PortDecoder::default();
    let sent = [90, 91, 92, 93];
    let first = fixture(&FIRST);
    let second = fixture(&REOPEN);
    assert_eq!(first.verify(&FIRST, sent, 1_000, &mut decoder), Ok([10; 4]));
    assert!(second.verify(&REOPEN, sent, 1_000, &mut decoder).is_err());
    decoder.reset();
    assert_eq!(
        second.verify(&REOPEN, sent, 1_000, &mut decoder),
        Ok([10; 4])
    );
}

#[test]
fn wire_transport_and_host_queue_errors_are_not_decoder_skips() {
    let check = |capture: &Capture| {
        assert!(
            capture
                .verify(&FIRST, [90; 4], 1_000, &mut PortDecoder::default())
                .is_err()
        );
    };
    let mut capture = fixture(&FIRST);
    assert!(
        capture
            .verify(&FIRST, [90; 4], 0, &mut PortDecoder::default())
            .is_err()
    );
    for index in 0..4 {
        for word in 0..usize::from(capture.packets[index].count) {
            capture.packets[index].words[word] ^= 1;
            check(&capture);
            capture.packets[index].words[word] ^= 1;
        }
    }
    for count in [0, 1, 3, 4, u8::MAX] {
        capture.packets[1].count = count;
        check(&capture);
    }
    let mut capture = fixture(&FIRST);
    let original = capture.packets[2];
    capture.packets[2].received_ns = 89;
    check(&capture);
    capture.packets[2] = original;
    capture.packets[2].timestamp = 9;
    check(&capture);
    capture.packets[2] = original;
    capture.packets.swap(0, 1);
    check(&capture);
    capture.packets.swap(0, 1);
    capture.used -= 1;
    check(&capture);
    for _ in 0..6 {
        capture.push(original);
    }
    assert_eq!((capture.used, capture.dropped), (8, 1));
    check(&capture);
}
