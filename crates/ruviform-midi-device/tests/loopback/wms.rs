//! Manual Windows MIDI Services diagnostic A ↔ B only. Never enumerate,
//! configure or transmit to user hardware, nor opt the system backend in.

use super::{Capture, FIRST, Observation, PortDecoder, REOPEN};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "../../src/wms/abi.rs"]
mod abi;

#[test]
#[ignore = "RVF_WMS_DIAGNOSTICS=1 on Windows with isolated MIDI Services diagnostic endpoints"]
fn diagnostic_ump_round_trip() {
    if std::env::var("RVF_WMS_DIAGNOSTICS").as_deref() != Ok("1") {
        eprintln!("WMS NotRun: diagnostic loopback not explicitly selected");
        return;
    }
    let Ok(_apartment) = abi::Apartment::init() else {
        eprintln!("WMS NotRun: WinRT MTA unavailable");
        return;
    };
    let Ok((a, b, frequency, immediate)) = abi::diagnostics() else {
        eprintln!("WMS NotRun: in-box MIDI Services diagnostics or clock unavailable");
        return;
    };
    if a.is_empty() || b.is_empty() || a == b || frequency == 0 {
        eprintln!("WMS NotRun: distinct diagnostic pair and clock required");
        return;
    }
    let mut ran = false;
    for (source, target) in [(&a, &b), (&b, &a)] {
        let mut decoder = PortDecoder::default();
        for expected in [&FIRST, &REOPEN] {
            let Some((session, closing, tx, rx)) = abi::pair(source, target) else {
                assert!(!ran, "diagnostic pair unavailable after first run");
                eprintln!("WMS NotRun: session or diagnostic pair unavailable");
                return;
            };
            let capture = Arc::new(Mutex::new(Capture::default()));
            let shared = Arc::clone(&capture);
            let start = Instant::now();
            let subscription = rx
                .listen(move |count, words, timestamp| {
                    // No borrowed WinRT object escapes the handler. No panic or
                    // unbounded growth under pressure. Not an audio RT callback.
                    let mut queue = shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    queue.push(Observation {
                        words,
                        count,
                        timestamp,
                        received_ns: start.elapsed().as_nanos(),
                    });
                })
                .unwrap();
            if !rx.open().unwrap() || !tx.open().unwrap() {
                subscription.remove().unwrap();
                closing.close().unwrap();
                assert!(!ran, "cannot reopen diagnostic pair");
                eprintln!("WMS NotRun: diagnostic endpoints not provisioned");
                return;
            }
            assert_eq!(&tx.identity().unwrap(), source);
            assert_eq!(&rx.identity().unwrap(), target);
            let sent = expected.map(|words| {
                let now = start.elapsed().as_nanos();
                let flags = tx.send(immediate, words).unwrap();
                // MidiSendMessageResults.Succeeded and no Failed flag.
                assert_eq!(flags & 0x9000_0000, 0x8000_0000, "send failed: {flags:#x}");
                now
            });
            let deadline = Instant::now() + Duration::from_secs(3);
            while capture.lock().unwrap().used < expected.len() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(20));
            subscription.remove().unwrap();
            session.disconnect(&tx).unwrap();
            session.disconnect(&rx).unwrap();
            closing.close().unwrap();
            let queue = capture.lock().unwrap();
            eprintln!(
                "WMS from={source:?} to={target:?} clock_hz={frequency} sent_ns={sent:?} expected={expected:?} peak_queue={} capacity={} dropped={} observations={:?}",
                queue.used,
                queue.packets.len(),
                queue.dropped,
                &queue.packets[..queue.used]
            );
            let delays = queue
                .verify(expected, sent, frequency, &mut decoder)
                .expect("sent diagnostic words must arrive intact in the same order");
            eprintln!(
                "WMS callback_latency_ns={delays:?} decode_unsupported=1 (same-group conflict) decode_dropped=0"
            );
            decoder.reset();
            ran = true;
        }
    }
    eprintln!("WMS observed: diagnostic pair only; neither hardware nor default adapter verified");
    eprintln!("verdict: Pass — isolated diagnostic pair round-trip");
}

/// Exercise the public driver on the SDK's diagnostic pair only, with
/// fresh sessions to prevent a successful first qualification leaking.
#[cfg(feature = "windows-midi-services")]
#[test]
#[ignore = "RVF_WMS_DIAGNOSTICS=1 and isolated Microsoft diagnostics pair"]
fn qualified_ump_adapter() {
    use ruviform_audio_core::midi_input::{MidiInputEnumerator, MidiReadStats};
    use ruviform_audio_core::midi_output::MidiOutputEnumerator;
    use ruviform_media_core::UmpDecoder;
    use ruviform_midi_device::wms::Loopback;
    if std::env::var("RVF_WMS_DIAGNOSTICS").as_deref() != Ok("1") {
        eprintln!("WMS adapter NotRun: diagnostics not opted in");
        return;
    }
    let Ok(pair) = Loopback::diagnostics() else {
        eprintln!("WMS adapter NotRun: diagnostic pair unavailable");
        return;
    };
    for tx in [0, 1] {
        let backend = pair
            .clone()
            .qualify_isolated()
            .expect("live pair must qualify independently");
        let inputs = backend.input_ports().unwrap();
        let outputs = backend.output_ports().unwrap();
        let rx = 1 - tx;
        assert_eq!(inputs[rx].info().id, pair.ids()[rx]);
        assert_eq!(outputs[tx].info().id, pair.ids()[tx]);
        let mut input = inputs[rx].open().unwrap();
        let mut output = outputs[tx].open().unwrap();
        let expected = UmpDecoder::new().decode_packet(&[
            0x4581_3e00,
            0xabcd_0000,
            0x45e1_0000,
            0x8123_4567,
            0x45e1_0000,
            0x8000_0000,
        ]);
        assert_eq!(expected.event_count, 3);
        let start = Instant::now();
        for event in expected.events() {
            output.send(*event).unwrap();
        }
        let mut received = Vec::with_capacity(4);
        while received.len() < 3 && start.elapsed() < Duration::from_secs(3) {
            assert_eq!(
                input.read(&mut received, 4).unwrap(),
                MidiReadStats::default()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            received.iter().map(|e| e.event).collect::<Vec<_>>(),
            expected.events()
        );
        for event in &received {
            assert!(event.stamp.ticks > 0);
            assert_eq!(
                Some(event.stamp.domain),
                inputs[rx].info().capabilities.clock_domain
            );
        }
        eprintln!(
            "WMS qualified adapter {tx}->{rx} elapsed={:?}, received={received:?}",
            start.elapsed()
        );
        output.close();
        input.close();
    }
    eprintln!("verdict: Pass — isolated WMS qualified adapter; no hardware claim");
}
