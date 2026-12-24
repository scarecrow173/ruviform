//! Loopback round-trip verifier — Issue #629 third slice.
//!
//! `#[ignore]`-gated manual real-device lane: the canonical lane is
//! `mise run test-midi-virtual-endpoint` (`--test loopback --
//! --ignored`); `test-midi-real-device` also collects it as part of
//! its all-`#[ignore]` sweep. Exercises the production
//! `midi_input`/`midi_output` port traits end to end over the real
//! OS backend: enumerate → name-match a loopback candidate pair →
//! open both → send a fixed channel-voice sequence → drain `read` →
//! verify payload, order, and timestamp invariants against an
//! independent expected list.
//!
//! Fail-closed by contract: with no provisioned loopback pair (the
//! common case — `WinMM` reports `MidiPortOrigin::Unknown` and cannot
//! prove a port is virtual), the test records `verdict: NotRun` and
//! returns without asserting. A bidirectional name match is a
//! *candidate*, not proof of a virtual endpoint — a Pass here is
//! OS-L1 "real OS API round-trip" evidence, never
//! `environment_kind=virtual-os-endpoint`.

use std::time::{Duration, Instant};

use ruviform_audio_core::device::DeviceError;
use ruviform_audio_core::midi_input::{
    MidiInput, MidiInputEnumerator, MidiInputPort, MidiReadStats, TimedMidiInput,
};
use ruviform_audio_core::midi_output::{MidiOutput, MidiOutputEnumerator, MidiOutputPort};
use ruviform_media_core::{
    ClockDomainId, MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, MidiProgram,
    MidiValue, NoteKey, TimestampProvenance,
};
use ruviform_midi_device::backend;

/// The fixed channel-voice sequence sent through the loopback and
/// verified on the receive side. Channel 3 and a non-center pitch
/// bend keep the values distinctive; every value is built from its
/// wire width (`from_u7`/`bend_from_u14`) so encode→decode is the
/// identity the codec contract guarantees. This list is an
/// independent literal oracle — the adapter under test never
/// generates expected values.
fn expected_channel_voice_sequence() -> [MidiEvent; 4] {
    let channel = MidiChannel::new(3).unwrap();
    let key = NoteKey::new(60).unwrap();
    [
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::NoteOn {
                key,
                velocity: MidiValue::from_u7(100),
            },
        },
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::ControlChange {
                controller: MidiController::new(10).unwrap(),
                value: MidiValue::from_u7(90),
            },
        },
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::PitchBend {
                value: MidiValue::bend_from_u14(0x2A00),
            },
        },
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::NoteOff {
                key,
                velocity: MidiValue::from_u7(64),
            },
        },
    ]
}

/// Pairs each output port with the first still-unclaimed input port
/// of the same `info().name` — the same bidirectional-name signature
/// the capability probe reports as a loopback-style candidate. Port
/// ids differ per direction (`winmm:{i}` vs `winmm-out:{i}`), so the
/// name is the only honest cross-direction key `WinMM` exposes.
fn loopback_pair_candidates(
    mut inputs: Vec<Box<dyn MidiInputPort>>,
    outputs: Vec<Box<dyn MidiOutputPort>>,
) -> Vec<(Box<dyn MidiInputPort>, Box<dyn MidiOutputPort>)> {
    let mut pairs = Vec::new();
    for out_port in outputs {
        let out_name = out_port.info().name.clone();
        if let Some(index) = inputs.iter().position(|p| p.info().name == out_name) {
            let in_port = inputs.swap_remove(index);
            pairs.push((in_port, out_port));
        }
    }
    pairs
}

/// Order-preserving subsequence check: every expected event must
/// appear in `observed` in order, but extra traffic between matches
/// is tolerated (a loopback may carry unrelated messages).
fn is_ordered_subsequence(observed: &[TimedMidiInput], expected: &[MidiEvent]) -> bool {
    let mut cursor = observed.iter();
    expected
        .iter()
        .all(|want| cursor.any(|got| &got.event == want))
}

// A read can acknowledge notifications even when it returns no events.
// Pressure describes messages, not additional events or losses.
fn accumulate(total: &mut MidiReadStats, delta: MidiReadStats) {
    total.dropped = total.dropped.saturating_add(delta.dropped);
    total.unsupported = total.unsupported.saturating_add(delta.unsupported);
    total.pressure_notifications = total
        .pressure_notifications
        .saturating_add(delta.pressure_notifications);
}

fn pressure_observation(total: MidiReadStats) -> &'static str {
    if total.pressure_notifications == 0 {
        "NotRun"
    } else {
        "Observed"
    }
}

fn report_pressure(lane: &str, total: MidiReadStats) {
    // Independent of both the round-trip verdict and the RF762 receipt grammar.
    eprintln!(
        "{lane} MOREDATA: {} pressure_notifications={} dropped={} unsupported={}",
        pressure_observation(total),
        total.pressure_notifications,
        total.dropped,
        total.unsupported
    );
}

/// Drains the open input until the expected sequence is observed as
/// an ordered subsequence or the deadline expires. Returns the
/// accumulated events plus independent pressure and loss counters.
fn drain_until_match(
    input: &mut dyn MidiInput,
    expected: &[MidiEvent],
    deadline: Duration,
) -> (Vec<TimedMidiInput>, MidiReadStats) {
    let started = Instant::now();
    let mut observed = Vec::new();
    let mut buf = Vec::new();
    let mut total = MidiReadStats::default();
    while started.elapsed() < deadline {
        buf.clear();
        match input.read(&mut buf, 64) {
            Ok(stats) => {
                accumulate(&mut total, stats);
                observed.append(&mut buf);
            }
            Err(error) => panic!("verdict: Fail — read on open input failed: {error:?}"),
        }
        if is_ordered_subsequence(&observed, expected) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    (observed, total)
}

#[test]
fn pressure_receipt_counts_empty_reads_without_inventing_events_or_losses() {
    use ruviform_media_core::{InputStamp, TimeBase};

    struct Script(u8);
    impl MidiInput for Script {
        fn read(
            &mut self,
            out: &mut Vec<TimedMidiInput>,
            max_events: usize,
        ) -> Result<MidiReadStats, DeviceError> {
            self.0 += 1;
            if self.0 == 1 {
                return Ok(MidiReadStats::with_pressure(0, 1, 1));
            }
            assert_eq!(self.0, 2);
            assert!(max_events > 0);
            out.push(TimedMidiInput {
                stamp: InputStamp {
                    ticks: 19,
                    base: TimeBase::new(1, 1000).unwrap(),
                    domain: ClockDomainId::new(42),
                    provenance: TimestampProvenance::Carried,
                },
                event: expected_channel_voice_sequence()[3],
            });
            Ok(MidiReadStats::with_pressure(0, 0, 1))
        }
    }
    assert_eq!(
        pressure_observation(MidiReadStats::with_unsupported(4, 2)),
        "NotRun"
    );
    let expected = [expected_channel_voice_sequence()[3]];
    let (observed, total) = drain_until_match(&mut Script(0), &expected, Duration::from_secs(3));
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].event, expected[0]);
    assert_eq!(total, MidiReadStats::with_pressure(0, 1, 2));
    assert_eq!(pressure_observation(total), "Observed");
    let mut full = MidiReadStats::with_pressure(u64::MAX, u64::MAX, u64::MAX);
    accumulate(&mut full, MidiReadStats::with_pressure(1, 2, 3));
    assert_eq!(
        full,
        MidiReadStats::with_pressure(u64::MAX, u64::MAX, u64::MAX)
    );
}

/// Enumerates both directions through the production enumerators and
/// selects the first loopback pair candidate. Every `NotRun` verdict
/// is printed here; `None` means the environment cannot run the
/// verifier (honest skip — never a failure).
fn select_loopback_pair(
    reference_name: Option<&str>,
    enumerate_only: bool,
) -> Option<(Box<dyn MidiInputPort>, Box<dyn MidiOutputPort>)> {
    let backend_in: Box<dyn MidiInputEnumerator> = Box::new(backend());
    let backend_out: Box<dyn MidiOutputEnumerator> = Box::new(backend());
    let inputs = match backend_in.input_ports() {
        Ok(ports) => ports,
        Err(error) => {
            eprintln!("verdict: NotRun — input enumeration unavailable ({error:?})");
            return None;
        }
    };
    let outputs = match backend_out.output_ports() {
        Ok(ports) => ports,
        Err(error) => {
            eprintln!("verdict: NotRun — output enumeration unavailable ({error:?})");
            return None;
        }
    };
    eprintln!(
        "enumerated: {} input ports, {} output ports",
        inputs.len(),
        outputs.len()
    );

    let (inputs, outputs) = if let Some(name) = reference_name {
        let matching_inputs = inputs
            .into_iter()
            .filter(|port| port.info().name == name)
            .collect::<Vec<_>>();
        let matching_outputs = outputs
            .into_iter()
            .filter(|port| port.info().name == name)
            .collect::<Vec<_>>();
        eprintln!(
            "RF762 enum {} {}",
            matching_inputs.len(),
            matching_outputs.len()
        );
        if enumerate_only || matching_inputs.len() != 1 || matching_outputs.len() != 1 {
            return None;
        }
        (matching_inputs, matching_outputs)
    } else {
        (inputs, outputs)
    };
    let mut pairs = loopback_pair_candidates(inputs, outputs);
    if pairs.is_empty() {
        eprintln!(
            "verdict: NotRun — NOT_PROVISIONED (no bidirectional name match; \
             provision a loopMIDI/Windows MIDI Services loopback pair first)"
        );
        return None;
    }
    for (index, (in_port, out_port)) in pairs.iter().enumerate() {
        let in_info = in_port.info();
        let out_info = out_port.info();
        eprintln!(
            "  candidate[{index}]: in id={} name={:?} | out id={} name={:?}",
            in_info.id, in_info.name, out_info.id, out_info.name
        );
    }
    Some(pairs.swap_remove(0))
}

/// Timestamp contract for a stamped port — the same invariants
/// `ports.rs` fixes: declared clock domain, `Carried` provenance,
/// non-decreasing driver ticks. Unstamped ports skip the check.
fn assert_stamp_contract(
    observed: &[TimedMidiInput],
    provides_timestamps: bool,
    clock_domain: Option<ClockDomainId>,
) {
    if !provides_timestamps {
        return;
    }
    let declared_domain = clock_domain.expect("stamped port declares a domain");
    let mut prev_ticks = None;
    for event in observed {
        assert_eq!(
            event.stamp.domain, declared_domain,
            "events must be stamped in the port's declared domain"
        );
        assert_eq!(event.stamp.provenance, TimestampProvenance::Carried);
        if let Some(prev) = prev_ticks {
            assert!(
                event.stamp.ticks >= prev,
                "driver ticks must be non-decreasing"
            );
        }
        prev_ticks = Some(event.stamp.ticks);
    }
}

/// Loopback round-trip verifier — the Issue #629 AC2 evidence path.
///
/// Manual opt-in: `cargo test -p ruviform-midi-device --test loopback
/// -- --ignored` (canonical lane: `mise run
/// test-midi-virtual-endpoint`).
/// Honest `NotRun` when the backend is unavailable, a direction has
/// no ports, or no bidirectional name match exists — a name match
/// alone is a candidate, and a matched pair that fails to round-trip
/// is a real `Fail` (panic with the observed sequence dumped).
#[test]
#[ignore = "requires a provisioned MIDI loopback pair; manual opt-in check"]
fn loopback_round_trip() {
    let reference_name = std::env::var("RVF_MIDI_REFERENCE_PORT").ok();
    let enumerate_only = std::env::var_os("RVF_MIDI_REFERENCE_ENUM_ONLY").is_some();
    if reference_name.is_some() {
        eprintln!("RF762 arch {}", std::env::consts::ARCH);
    }
    let Some((in_port, out_port)) = select_loopback_pair(reference_name.as_deref(), enumerate_only)
    else {
        return;
    };
    let in_info = in_port.info();
    let out_info = out_port.info();
    let mut input: Box<dyn MidiInput> = in_port.open().unwrap_or_else(|error| {
        panic!("verdict: Fail — matched input port failed to open: {error:?}")
    });
    // Input opens first so nothing sent below can arrive before the
    // subscription exists.
    let mut output: Box<dyn MidiOutput> = out_port.open().unwrap_or_else(|error| {
        panic!("verdict: Fail — matched output port failed to open: {error:?}")
    });

    let expected = expected_channel_voice_sequence();
    let started = Instant::now();
    for event in &expected {
        output
            .send(*event)
            .expect("send loopback event through matched output port");
        // WinMM short messages are queued driver-side; a small gap
        // keeps the loopback's forwarding observable per event.
        std::thread::sleep(Duration::from_millis(30));
    }

    let (observed, total) = drain_until_match(&mut *input, &expected, Duration::from_secs(3));
    report_pressure("channel voice", total);
    let (dropped, unsupported) = (total.dropped, total.unsupported);

    if reference_name.is_some() {
        if let Some(domain) = in_info.capabilities.clock_domain {
            eprintln!("RF762 declared_domain {}", domain.get());
        }
        eprintln!("RF762 counts {} {dropped} {unsupported}", expected.len());
        for input in &observed {
            let stamp = input.stamp;
            let index = expected.iter().position(|event| event == &input.event);
            let fixture_event = index.map_or(-1, |i| i32::try_from(i).unwrap());
            eprintln!(
                "RF762 event {fixture_event} {} {} {:?} {} {}",
                stamp.ticks,
                stamp.domain.get(),
                stamp.provenance,
                stamp.base.numerator(),
                stamp.base.denominator()
            );
        }
    }

    if !is_ordered_subsequence(&observed, &expected) {
        eprintln!("verdict: Fail — expected sequence did not round-trip");
        eprintln!("  expected: {expected:?}");
        eprintln!(
            "  observed ({} events): {:?}",
            observed.len(),
            observed.iter().map(|e| &e.event).collect::<Vec<_>>()
        );
        panic!("loopback round-trip did not reproduce the expected sequence");
    }

    // The tick span is a driver-domain observation only; the input
    // clock domain is not comparable to send wall-clock time.
    assert_stamp_contract(
        &observed,
        in_info.capabilities.provides_timestamps,
        in_info.capabilities.clock_domain,
    );
    let tick_span = match (observed.first(), observed.last()) {
        (Some(first), Some(last)) => Some(last.stamp.ticks - first.stamp.ticks),
        _ => None,
    };
    eprintln!("verdict: Pass — round-trip observed through real OS ports");
    eprintln!(
        "  pair: in id={} name={:?} | out id={} name={:?}",
        in_info.id, in_info.name, out_info.id, out_info.name
    );
    eprintln!(
        "  sent={} observed={} matched={} dropped={} unsupported={} elapsed={:?} tick_span={tick_span:?}",
        expected.len(),
        observed.len(),
        expected.len(),
        dropped,
        unsupported,
        started.elapsed(),
    );
    eprintln!(
        "  evidence note: name match is a candidate, not proof of a virtual \
         endpoint (`MidiPortOrigin::Unknown`) — this is OS-L1 round-trip \
         evidence, not `virtual-os-endpoint`"
    );

    input.close();
    assert!(matches!(
        input.read(&mut Vec::new(), 64),
        Err(DeviceError::StreamInvalidated)
    ));
    output.close();
    assert!(matches!(
        output.send(expected[0]),
        Err(DeviceError::StreamInvalidated)
    ));
    if reference_name.is_some() {
        eprintln!("RF762 complete");
    }
}

/// Real-device smoke for the output path on a *known* Windows synth —
/// independent of any loopback pair. Sends only non-audible messages
/// (`ProgramChange` / `ControlChange` / `NoteOff` — no `NoteOn`, so
/// nothing sounds) through `midiOut*` to prove the send path reaches a
/// real `WinMM` device. `GS Wavetable Synth` ships in-box on Windows;
/// hosts without it record `NotRun`.
#[test]
#[ignore = "requires a MIDI output device (GS Wavetable Synth); manual opt-in check"]
fn real_device_silent_output_smoke() {
    let backend: Box<dyn MidiOutputEnumerator> = Box::new(backend());
    let ports = match backend.output_ports() {
        Ok(ports) => ports,
        Err(error) => {
            eprintln!("verdict: NotRun — output enumeration unavailable ({error:?})");
            return;
        }
    };
    let Some(port) = ports
        .into_iter()
        .find(|p| p.info().name.to_lowercase().contains("gs wavetable"))
    else {
        eprintln!("verdict: NotRun — no 'GS Wavetable' output port on this host");
        return;
    };

    let info = port.info();
    eprintln!(
        "port: id={} name={:?} origin={:?}",
        info.id, info.name, info.origin
    );
    let mut output: Box<dyn MidiOutput> = port.open().unwrap_or_else(|error| {
        panic!("verdict: Fail — 'GS Wavetable' output port failed to open: {error:?}")
    });

    let channel = MidiChannel::new(0).unwrap();
    let silent_messages = [
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::ProgramChange {
                program: MidiProgram::new(5).unwrap(),
            },
        },
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::ControlChange {
                controller: MidiController::new(7).unwrap(),
                value: MidiValue::from_u7(64),
            },
        },
        MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind: MidiKind::NoteOff {
                key: NoteKey::new(60).unwrap(),
                velocity: MidiValue::from_u7(0),
            },
        },
    ];
    for event in &silent_messages {
        output
            .send(*event)
            .expect("send silent message through real WinMM output");
    }

    output.close();
    assert!(matches!(
        output.send(silent_messages[0]),
        Err(DeviceError::StreamInvalidated)
    ));
    eprintln!("verdict: Pass — silent messages accepted by real WinMM output port");
}

/// Only a deliberately designated loopback may receive transport commands.
/// Do not select physical instruments merely because their names match.
#[cfg(windows)]
#[test]
#[ignore = "set RVF_MIDI_SYNC_LOOPBACK to an isolated, uniquely named loopback pair"]
fn mixed_sync_roundtrip() {
    use ruviform_media_core::{
        MidiLive1::{Sync, Voice},
        MidiSync1, SongPosition14,
    };
    let Ok(name) = std::env::var("RVF_MIDI_SYNC_LOOPBACK") else {
        eprintln!("verdict: NotRun (no isolated sync loopback)");
        return;
    };
    let Some((port, _)) = select_loopback_pair(Some(&name), false) else {
        eprintln!("verdict: NotRun (no unique sync pair)");
        return;
    };
    let mut input = port.open_with_sync().expect("open mixed input");
    assert!(matches!(port.open(), Err(DeviceError::DeviceBusy)));
    send_sync_packets(&name);
    let mut got = Vec::new();
    let mut total = MidiReadStats::default();
    let start = Instant::now();
    while got.len() < 7 && start.elapsed() < Duration::from_secs(3) {
        let stats = input.read(&mut got, 8).unwrap();
        assert_eq!((stats.dropped, stats.unsupported), (0, 0));
        accumulate(&mut total, stats);
        std::thread::sleep(Duration::from_millis(5));
    }
    let voice = |kind| {
        Voice(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind,
        })
    };
    let key = NoteKey::new(60).unwrap();
    assert_eq!(
        got.iter().map(|e| e.event).collect::<Vec<_>>(),
        [
            Sync(MidiSync1::Start),
            voice(MidiKind::NoteOn {
                key,
                velocity: MidiValue::from_u7(64)
            }),
            Sync(MidiSync1::Clock),
            Sync(MidiSync1::SongPosition(SongPosition14::new(257).unwrap())),
            Sync(MidiSync1::Stop),
            Sync(MidiSync1::Continue),
            voice(MidiKind::NoteOff {
                key,
                velocity: MidiValue::from_u7(32)
            })
        ]
    );
    assert!(got.iter().all(
        |e| Some(e.stamp.domain) == port.info().capabilities.clock_domain
            && e.stamp.provenance == TimestampProvenance::Carried
    ));
    assert!(got.windows(2).all(|w| w[0].stamp.ticks <= w[1].stamp.ticks));
    report_pressure("mixed sync", total);
    input.close();
    assert!(matches!(
        input.read(&mut got, 1),
        Err(DeviceError::StreamInvalidated)
    ));
    drop(input);
    drop(port);
    verify_legacy_sync_filter(&name);
    eprintln!("verdict: Pass — mixed sync round-trip and legacy filter verified");
}

// Re-enumerate the *same explicitly selected isolated pair*. Fresh input must
// have no stale data, and the original API must still reject the five sync
// packets rather than silently promoting them to voice events.
#[cfg(windows)]
fn verify_legacy_sync_filter(name: &str) {
    let (port, _) = select_loopback_pair(Some(name), false).expect("lost selected pair on reopen");
    let mut input = port.open().expect("reopen in voice-only mode");
    assert!(matches!(
        port.open_with_sync(),
        Err(DeviceError::DeviceBusy)
    ));
    let mut events = Vec::new();
    assert_eq!(
        input.read(&mut events, 8).unwrap(),
        MidiReadStats::default()
    );
    assert_eq!(events.len(), 0);
    send_sync_packets(name);
    let mut total = input.read(&mut events, 0).unwrap();
    assert_eq!(events.len(), 0);
    let start = Instant::now();
    while (events.len() < 2 || total.unsupported < 5) && start.elapsed() < Duration::from_secs(3) {
        accumulate(&mut total, input.read(&mut events, 2).unwrap());
        std::thread::sleep(Duration::from_millis(5));
    }
    report_pressure("voice-only reopen", total);
    assert_eq!((total.dropped, total.unsupported), (0, 5));
    let key = NoteKey::new(60).unwrap();
    let expected = [
        MidiKind::NoteOn {
            key,
            velocity: MidiValue::from_u7(64),
        },
        MidiKind::NoteOff {
            key,
            velocity: MidiValue::from_u7(32),
        },
    ]
    .map(|kind| MidiEvent {
        group: MidiGroup::ZERO,
        channel: MidiChannel::new(0).unwrap(),
        kind,
    });
    assert_eq!(events.iter().map(|e| e.event).collect::<Vec<_>>(), expected);
    assert_stamp_contract(&events, true, port.info().capabilities.clock_domain);
    input.close();
}

#[cfg(windows)]
#[expect(unsafe_code)]
fn send_sync_packets(name: &str) {
    use windows_sys::Win32::Media::Audio::{self, MIDIOUTCAPSW};
    // SAFETY: WinMM device count has no preconditions.
    let matches: Vec<_> = (0..unsafe { Audio::midiOutGetNumDevs() })
        .filter(|&index| {
            let mut caps = MIDIOUTCAPSW::default();
            // SAFETY: the out-struct is writable and the supplied size is exact.
            if unsafe {
                Audio::midiOutGetDevCapsW(
                    index as usize,
                    &raw mut caps,
                    u32::try_from(size_of::<MIDIOUTCAPSW>()).unwrap(),
                )
            } != 0
            {
                return false;
            }
            let label = caps.szPname;
            let end = label.iter().position(|&x| x == 0).unwrap_or(label.len());
            String::from_utf16_lossy(&label[..end]) == name
        })
        .collect();
    assert_eq!(matches.len(), 1);
    let mut handle = std::ptr::null_mut();
    // SAFETY: valid out handle, no callback, exactly one close below.
    assert_eq!(
        unsafe { Audio::midiOutOpen(&raw mut handle, matches[0], 0, 0, 0) },
        0
    );
    let packets = [
        0xfa,
        0x0040_3c90,
        0xf8,
        0x0002_01f2,
        0xfc,
        0xfb,
        0x0020_3c80,
    ];
    // SAFETY: packed short messages are passed by value while the handle is open.
    let results = packets.map(|p| unsafe { Audio::midiOutShortMsg(handle, p) });
    // SAFETY: no long messages, exactly one close for this open.
    let closed = unsafe { Audio::midiOutClose(handle) };
    assert_eq!(results, [0; 7]);
    assert_eq!(closed, 0);
}

#[path = "loopback/ump.rs"]
mod ump;
