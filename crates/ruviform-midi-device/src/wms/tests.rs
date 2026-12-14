//! OS-independent exercise of the exact session, port traits and callback
//! path. Only the final two-word Write is replaced by a recording sink.
use super::*;
use ruviform_media_core::{MidiKind, UmpDecoder};

#[derive(Default)]
struct Sink {
    packets: RefCell<Vec<(usize, [u32; 2])>>,
    failure: RefCell<Option<DeviceError>>,
}

impl Wire for Rc<Sink> {
    fn send(&self, side: usize, words: &[u32]) -> DeviceResult<()> {
        if let Some(err) = *self.failure.borrow() {
            return Err(err);
        }
        self.packets
            .borrow_mut()
            .push((side, words.try_into().unwrap()));
        Ok(())
    }
}

fn inject(state: &mut State, side: usize, packet: &[u32], timestamp: u64) {
    let mut words = [0; 4];
    words[..packet.len()].copy_from_slice(packet);
    state.receive(side, u8::try_from(packet.len()).unwrap(), words, timestamp);
}

fn handshake(mut alter: impl FnMut(usize, usize, &mut Vec<u32>)) -> State {
    let mut state = State::new(time_base(10_000_000).unwrap());
    for (tx, probe) in PROBES.iter().enumerate() {
        for (i, packet) in probe.iter().enumerate() {
            state.sent[tx] += 1;
            let mut words = packet.to_vec();
            alter(tx, i, &mut words);
            if !words.is_empty() {
                inject(&mut state, 1 - tx, &words, 10);
            }
        }
    }
    state
}

fn fixture() -> (WindowsMidiServices, Arc<Shared>, Rc<Sink>) {
    let shared = Arc::new(Shared(Mutex::new(handshake(|_, _, _| {}))));
    let sink = Rc::new(Sink::default());
    let backend = WindowsMidiServices::finish(Session {
        wire: Box::new(Rc::clone(&sink)),
        shared: Arc::clone(&shared),
        ids: ["a".into(), "b".into()],
        names: ["same".into(), "same".into()],
    })
    .unwrap();
    (backend, shared, sink)
}

#[test]
fn fail_closed_for_foreign_missing_changed_duplicated_or_untimed_proof() {
    assert!(time_base(0).is_err());
    assert!(time_base(1 << 32).is_err());
    for (side, packets) in PROBES.iter().enumerate() {
        for (index, packet) in packets.iter().enumerate() {
            for word in 0..=packet.len() {
                let mut bad = handshake(|s, i, words| {
                    if s == side && index == i {
                        if word == packet.len() {
                            words.clear();
                        } else {
                            words[word] ^= 1;
                        }
                    }
                });
                assert_eq!(bad.qualify(), Err(DeviceError::Unsupported));
            }
        }
    }
    let mut state = handshake(|_, _, _| {});
    inject(&mut state, 1, PROBES[0][0], 10);
    assert_eq!(state.qualify(), Err(DeviceError::Unsupported));
    for (side, packets) in PROBES.iter().enumerate() {
        let mut state = State::new(time_base(1).unwrap());
        state.sent[side] = 1;
        inject(&mut state, side, packets[0], 10);
        assert_eq!(state.check(), Err(DeviceError::Unsupported));
        let mut state = State::new(time_base(1).unwrap());
        state.sent[side] = 1;
        inject(&mut state, 1 - side, packets[0], 0);
        assert_eq!(state.check(), Err(DeviceError::ClockDiscontinuity));
    }
}

#[test]
fn independent_one_shot_ports_keep_direction_group_precision_and_domain() {
    let (backend, shared, sink) = fixture();
    let inputs = backend.input_ports().unwrap();
    let outputs = backend.output_ports().unwrap();
    let info = inputs[1].info();
    assert_eq!(info.id, "b");
    let caps = info.capabilities;
    assert!(caps.provides_timestamps && caps.supports_ump);
    assert_eq!(
        caps.protocols.ump_midi1_channel_voice,
        MidiSupport::Supported
    );
    assert_eq!(caps.protocols.midi1_channel_voice, MidiSupport::Unsupported);
    let tx = outputs[0].info();
    assert_eq!(tx.id, "a");
    assert_eq!(tx.capabilities.clock_domain, None);
    assert_eq!(
        tx.capabilities.protocols.ump_midi1_channel_voice,
        MidiSupport::Unsupported
    );
    assert_eq!(
        tx.capabilities.protocols.ump_midi2_channel_voice,
        MidiSupport::Supported
    );
    let mut input = inputs[1].open().unwrap();
    let mut output = outputs[0].open().unwrap();
    let mut other = inputs[0].open().unwrap();
    let next = backend.input_ports().unwrap();
    assert!(matches!(next[1].open(), Err(DeviceError::DeviceBusy)));
    assert!(matches!(
        backend.output_ports().unwrap()[0].open(),
        Err(DeviceError::DeviceBusy)
    ));
    for p in [
        &[0x2390_3c41][..],
        &[0x4591_3e00, 0xabcd_0000],
        &[0x45e1_0000, 0x8123_4567],
        &[0x4390_3c00, 0x1234_0000],
        &[0x0020_0001],
    ] {
        inject(&mut shared.lock(), 1, p, 23);
    }
    let mut out = Vec::with_capacity(4);
    assert_eq!(other.read(&mut out, 8).unwrap(), MidiReadStats::default());
    assert_eq!(out, []);
    assert_eq!(
        input.read(&mut out, 8).unwrap(),
        MidiReadStats::with_unsupported(0, 2)
    );
    assert_eq!(out.len(), 3);
    for event in &out {
        assert_eq!(event.stamp.domain, caps.clock_domain.unwrap());
        assert_eq!(event.stamp.base, time_base(10_000_000).unwrap());
        assert_eq!(event.stamp.ticks, 23);
        assert_eq!(event.stamp.provenance, TimestampProvenance::Carried);
    }
    for event in &out[1..] {
        output.send(event.event).unwrap();
    }
    assert_eq!(
        *sink.packets.borrow(),
        [
            (0, [0x4591_3e00, 0xabcd_0000]),
            (0, [0x45e1_0000, 0x8123_4567])
        ]
    );
    input.close();
    input.close();
    assert!(matches!(inputs[1].open(), Err(DeviceError::DeviceBusy)));
    assert_eq!(input.read(&mut out, 2), Err(DeviceError::StreamInvalidated));
    let mut reopened = next[1].open().unwrap();
    inject(&mut shared.lock(), 1, &[0x4390_3c00, 0x1234_0000], 24);
    assert_eq!(
        reopened.read(&mut out, 1).unwrap(),
        MidiReadStats::default()
    );
    assert_eq!(out.len(), 4);
    assert_ne!(out[3].stamp.domain, out[0].stamp.domain);
    output.close();
    assert_eq!(
        output.send(out[1].event),
        Err(DeviceError::StreamInvalidated)
    );
    assert!(backend.output_ports().unwrap()[0].open().is_ok());
}

#[test]
fn bounded_pair_commit_final_loss_and_sticky_hot_unplug() {
    for room in [0, 1, 2] {
        let (backend, shared, _) = fixture();
        let mut input = backend.input_ports().unwrap()[0].open().unwrap();
        for _ in 0..QUEUE_CAPACITY - room {
            inject(&mut shared.lock(), 0, &[0x2090_3c41], 20);
        }
        inject(&mut shared.lock(), 0, &[0x4191_3d03, 0xabcd_0022], 20);
        inject(&mut shared.lock(), 0, &[0x4090_3c00, 0x1234_0000], 21);
        shared.invalidate();
        inject(&mut shared.lock(), 0, &[0x2090_3c41], 22);
        assert!(matches!(
            backend.output_ports(),
            Err(DeviceError::StreamInvalidated)
        ));
        let mut out = Vec::with_capacity(QUEUE_CAPACITY);
        let dropped = if room == 2 { 0 } else { 2 };
        assert_eq!(
            input.read(&mut out, 0).unwrap(),
            MidiReadStats::with_unsupported(dropped, 1)
        );
        assert_eq!(
            input.read(&mut out, usize::MAX).unwrap(),
            MidiReadStats::default()
        );
        assert_eq!(
            out.len(),
            QUEUE_CAPACITY - room + usize::from(room == 2) * 2
        );
        if room == 2 {
            assert!(matches!(
                out[QUEUE_CAPACITY - 2].event.kind,
                MidiKind::NoteAttribute { .. }
            ));
            assert!(matches!(
                out[QUEUE_CAPACITY - 1].event.kind,
                MidiKind::NoteOn { .. }
            ));
        }
        assert_eq!(input.read(&mut out, 1), Err(DeviceError::StreamInvalidated));
    }
}

#[test]
fn explicit_clock_and_callback_faults_never_publish_bad_data() {
    for (count, ticks, error) in [
        (1, 9, DeviceError::ClockDiscontinuity),
        (0, 20, DeviceError::StreamInvalidated),
        (5, 20, DeviceError::StreamInvalidated),
    ] {
        let (backend, shared, _) = fixture();
        let mut input = backend.input_ports().unwrap()[0].open().unwrap();
        shared.lock().receive(0, count, [0x2090_3c41; 4], ticks);
        let mut out = Vec::new();
        assert_eq!(input.read(&mut out, 1), Err(error));
        assert_eq!(out, []);
        assert!(matches!(backend.input_ports(),Err(e) if e==error));
    }
}

#[test]
fn rejects_lossy_or_unpaired_output_and_does_not_retry_a_failed_send() {
    let (backend, _, sink) = fixture();
    let mut output = backend.output_ports().unwrap()[1].open().unwrap();
    let decoded = UmpDecoder::new().decode_packet(&[0x4191_3d03, 0xabcd_0022]);
    let [attribute, on] = decoded.events() else {
        panic!()
    };
    assert_eq!(output.send(*attribute), Err(DeviceError::Unsupported));
    let mut lossy = *on;
    if let MidiKind::NoteOn {
        ref mut velocity, ..
    } = lossy.kind
    {
        *velocity ^= 1;
    }
    assert_eq!(output.send(lossy), Err(DeviceError::Unsupported));
    assert!(sink.packets.borrow().is_empty());
    assert_eq!(accepted(0x8000_0000), Ok(()));
    for flags in [0, 0x9000_0000, 0x1000_0000] {
        assert!(accepted(flags).is_err());
    }
    *sink.failure.borrow_mut() = accepted(0x1001_0000).err();
    assert_eq!(output.send(*on), Err(DeviceError::Xrun));
    *sink.failure.borrow_mut() = None;
    output.send(*on).unwrap();
    assert_eq!(*sink.packets.borrow(), [(1, [0x4191_3d00, 0xabcd_0000])]);
    *sink.failure.borrow_mut() = accepted(0x1004_0000).err();
    assert_eq!(output.send(*on), Err(DeviceError::StreamInvalidated));
    *sink.failure.borrow_mut() = None;
    assert_eq!(output.send(*on), Err(DeviceError::StreamInvalidated));
    assert_eq!(sink.packets.borrow().len(), 1);
}

#[test]
fn message_boundary_cannot_smuggle_a_second_packet() {
    let (backend, shared, _) = fixture();
    let mut input = backend.input_ports().unwrap()[0].open().unwrap();
    for packet in [
        &[0x2090_3c41, 0x2090_3c41][..],
        &[0x4090_3c00],
        &[0x4090_3c00, 0xffff_0000, 0x2090_3c41],
    ] {
        inject(&mut shared.lock(), 0, packet, 11);
    }
    inject(&mut shared.lock(), 0, &[0x4090_3c00, 0xffff_0000], 12);
    let mut out = Vec::new();
    assert_eq!(
        input.read(&mut out, 4).unwrap(),
        MidiReadStats::with_unsupported(0, 3)
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].stamp.ticks, 12);
}

#[test]
fn conversion_and_callback_budgets() {
    use ruviform_media_core::{
        ChannelSet, MidiChannel, MpeAllocator, MpeExhaustionPolicy, MpeZone, MpeZoneId, NoteKey,
        UmpEncode, UmpEncoder, transcode_to_midi1,
    };
    for n in 7..=9 {
        let decoded = UmpDecoder::new().decode_packet(&[0x2090_3c41; 9][..n]);
        assert_eq!(decoded.event_count, n.min(8));
        assert_eq!(decoded.skipped, u32::from(n == 9));
    }
    let mut attr = UmpDecoder::new()
        .decode_packet(&[0x4191_3d03, 0xabcd_0022])
        .events()[0];
    let mut encoder = UmpEncoder::new();
    for n in 0..=128_u8 {
        attr.channel = MidiChannel::new(n >> 7).unwrap();
        attr.kind = MidiKind::NoteAttribute {
            key: NoteKey::new(n & 0x7f).unwrap(),
            attribute_type: 3,
            data: 34,
        };
        let result = encoder.encode(&attr, 0);
        assert_eq!(
            result,
            if n == 128 {
                UmpEncode::Skipped
            } else {
                UmpEncode::PendingAttribute
            }
        );
        assert_eq!(encoder.pending_count(), (usize::from(n) + 1).min(128));
    }
    assert_eq!(encoder.skipped(), 1);
    for n in 15..=17 {
        let report = transcode_to_midi1(&[attr; 17][..n], None, &mut [attr; 17]);
        assert_eq!(report.losses_total, n as u64);
        assert_eq!(report.losses().count(), n.min(16));
    }
    let zone = MpeZone::new(
        MpeZoneId(7),
        MidiChannel::new(0).unwrap(),
        ChannelSet::from_bits(0xfffe),
    )
    .unwrap();
    let mut mpe = MpeAllocator::new(zone, MpeExhaustionPolicy::StealOldest).unwrap();
    for n in 0..16_u8 {
        let result = mpe.allocate(NoteKey::new(n).unwrap()).unwrap();
        assert_eq!(mpe.active_count(), (usize::from(n) + 1).min(15));
        assert_eq!(
            result.displaced.map(|a| a.note.get()),
            (n == 15).then_some(0)
        );
    }
    assert!(!mpe.release(NoteKey::new(0).unwrap()));
    assert_eq!(mpe.release_all(), 15);
    assert_eq!(mpe.release_all(), 0);
    let mut q = Inbox::new(ClockDomainId::new(44));
    let capacity = q.queue.capacity();
    let base = time_base(10_000_000).unwrap();
    let start = std::time::Instant::now();
    for tick in 1..=100_000 {
        q.push(
            std::hint::black_box(&[0x4191_3d03, 0xabcd_0022]),
            tick,
            base,
        );
    }
    assert_eq!(q.queue.capacity(), capacity);
    assert_eq!(q.queue.len(), QUEUE_CAPACITY);
    assert_eq!(q.stats.dropped, 200_000 - QUEUE_CAPACITY as u64);
    eprintln!(
        "100k attributed callbacks without OS/lock: {:?}; queue={} bytes; inbox={} encoder={} mpe={}",
        start.elapsed(),
        capacity * size_of::<TimedMidiInput>(),
        size_of::<Inbox>(),
        size_of::<UmpEncoder>(),
        size_of::<MpeAllocator>()
    );
}
