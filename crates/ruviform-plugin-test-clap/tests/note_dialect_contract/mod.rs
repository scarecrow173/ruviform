//! Test-fixture acceptance shared by the real in-process and v21
//! out-of-process host paths. The fixture reports its raw ABI receipt
//! separately from the candidate output: an absent event is not a pass.

use ruviform_media_core::{
    MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, MidiValue, NoteIdentity, NoteKey,
    NoteLedger,
};
use ruviform_plugin_core::{Event, EventKind, EventLossStats};

#[test]
#[should_panic(expected = "missing or duplicate note probe completion")]
fn empty_exact_filter_is_not_a_completed_probe() {
    let _ = in_probe_process("nonexistent_note_dialect_probe", false);
}

pub(super) struct Probe {
    channel: u8,
    markers: &'static [u8],
    completion: String,
}

pub(super) fn in_probe_process(test_name: &str, ignored: bool) -> Option<Probe> {
    const FLAG: &str = "RUVIFORM_RF2052_NOTE_DIALECT";
    // Keep the cumulative channel-2 run. Each channel-0 control starts
    // with a fresh fixture, loss counters and report ledger.
    const CASES: &[(&str, u8, &[u8])] = &[
        (
            "legacy",
            2,
            &[50, 51, 52, 53, 54, 55, 56, 59, 60, 57, 61, 58],
        ),
        ("send-zero", 0, &[50, 51]),
        ("send-off", 0, &[50, 52]),
        ("raw-zero", 0, &[53, 54]),
        ("typed-zero", 0, &[56]),
        ("typed-off", 0, &[55, 57]),
        ("raw-off", 0, &[53, 58]),
    ];
    let selected = std::env::var_os(FLAG);
    for &(case, channel, markers) in CASES {
        let id = format!("{test_name}:{case}");
        let completion = format!("note-probe complete {id}");
        if let Some(child) = &selected {
            if child == id.as_str() {
                return Some(Probe {
                    channel,
                    markers,
                    completion,
                });
            }
            continue;
        }
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", test_name, "--nocapture"]);
        if ignored {
            command.arg("--ignored");
        }
        let output = command.env(FLAG, &id).output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{id} failed: {stdout}\n{stderr}");
        assert_eq!(
            stdout.lines().filter(|line| *line == completion).count(),
            1,
            "missing or duplicate note probe completion for {id}: {stdout}\n{stderr}",
        );
    }
    assert!(
        selected.is_none(),
        "unknown probe for {test_name}: {selected:?}"
    );
    None
}

fn midi(time: u32, channel: u8, kind: MidiKind) -> Event {
    Event::new(
        time,
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(channel).unwrap(),
            kind,
        }),
    )
}

fn cc(time: u32, channel: u8, controller: u8, value: u8) -> Event {
    midi(
        time,
        channel,
        MidiKind::ControlChange {
            controller: MidiController::new(controller).unwrap(),
            value: MidiValue::from_u7(value),
        },
    )
}

pub(super) fn check(probe: &Probe, mut run: impl FnMut(&[Event]) -> (Vec<Event>, EventLossStats)) {
    assert_ne!(probe.markers.len(), 0);
    let channel = probe.channel;
    let key = NoteKey::new(60).unwrap();
    let on = |velocity| midi(7, channel, MidiKind::NoteOn { key, velocity });
    let off = midi(7, channel, MidiKind::NoteOff { key, velocity: 0 });
    let full_attack = on(u32::MAX);
    let zero_attack = on(0);
    let identity = NoteIdentity {
        group: MidiGroup::ZERO,
        channel: MidiChannel::new(channel).unwrap(),
        key,
        note_id: None,
    };
    let mut ledger = NoteLedger::new();
    let mut skipped = 0;
    for &marker in probe.markers {
        let before = ledger.is_active(identity);
        let (input, report, loss, active) = match marker {
            50 => (Some(full_attack), None, 0, false),
            51 => (Some(zero_attack), None, 0, false),
            52 => (Some(off), None, 0, false),
            53 | 55 | 61 => (None, Some(full_attack), 0, true),
            // Raw MIDI zero releases. A typed zero attack has no v21
            // representation and must leave both active and idle states intact.
            54 => (None, Some(zero_attack), 0, false),
            56 | 60 => (None, None, 1, before),
            59 => (None, None, 5, before),
            57 | 58 => (None, Some(off), 0, false),
            _ => panic!("unknown marker {marker}"),
        };
        let mut events = vec![cc(2, channel, 7, marker)];
        events.extend(input);
        let (reports, stats) = run(&events);
        let mut expected: Vec<_> = report.into_iter().collect();
        expected.push(cc(21, 0, 119, marker));
        assert_eq!(reports, expected, "actual ABI case {marker}");
        if report.is_some() {
            let EventKind::Midi(delivered) = reports[0].kind() else {
                panic!("case {marker}: missing note report");
            };
            assert!(
                ledger.feed(&delivered),
                "case {marker}: no state transition"
            );
        }
        assert_eq!(ledger.is_active(identity), active, "case {marker}");
        assert_eq!(ledger.active_count(), usize::from(active), "case {marker}");
        skipped += loss;
        assert_eq!(
            stats,
            EventLossStats {
                input_skipped: 0,
                output_skipped: skipped,
                output_refused: 0,
            },
            "case {marker}: adapter loss counters",
        );
    }
    // libtest may have printed its test name without a trailing newline.
    println!("\n{}", probe.completion);
}
