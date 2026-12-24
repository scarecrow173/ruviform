//! Test-fixture acceptance shared by the real in-process and v21
//! out-of-process host paths. The fixture reports its raw ABI receipt
//! separately from the candidate output: an absent event is not a pass.

use ruviform_media_core::{
    MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, MidiValue, NoteIdentity, NoteKey,
    NoteLedger,
};
use ruviform_plugin_core::{Event, EventKind, EventLossStats};

pub(super) fn in_probe_process(test_name: &str, ignored: bool) -> bool {
    const FLAG: &str = "RUVIFORM_RF2052_NOTE_DIALECT";
    if std::env::var_os(FLAG).is_some() {
        return true;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test_name, "--nocapture"]);
    if ignored {
        command.arg("--ignored");
    }
    let status = command.env(FLAG, "1").status().unwrap();
    assert!(status.success(), "isolated real ABI test did not pass");
    false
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

fn cc(time: u32, controller: u8, value: u8) -> Event {
    midi(
        time,
        0,
        MidiKind::ControlChange {
            controller: MidiController::new(controller).unwrap(),
            value: MidiValue::from_u7(value),
        },
    )
}

pub(super) fn check(mut run: impl FnMut(&[Event]) -> (Vec<Event>, EventLossStats)) {
    let key = NoteKey::new(60).unwrap();
    let on = |velocity| midi(7, 2, MidiKind::NoteOn { key, velocity });
    let off = midi(7, 2, MidiKind::NoteOff { key, velocity: 0 });
    let full_attack = on(u32::MAX);
    let zero_attack = on(0);
    let identity = NoteIdentity {
        group: MidiGroup::ZERO,
        channel: MidiChannel::new(2).unwrap(),
        key,
        note_id: None,
    };
    let mut ledger = NoteLedger::new();
    let mut skipped = 0;
    // marker, optional delivered note, expected report, new output
    // skips, expected active state after feeding only actual reports.
    // Raw on-zero remains the old canonical NoteOn(0) spelling;
    // its effective state is Off. The typed on-zero must not arrive as
    // that spelling. All directions have independent positive controls.
    for (marker, input, report, loss, active) in [
        (50, Some(full_attack), None, 0, false),
        (51, Some(zero_attack), None, 0, false),
        (52, Some(off), None, 0, false),
        (53, None, Some(full_attack), 0, true),
        (54, None, Some(zero_attack), 0, false),
        (55, None, Some(full_attack), 0, true),
        (56, None, None, 1, true),
        (59, None, None, 5, true),
        (60, None, None, 1, true),
        (57, None, Some(off), 0, false),
        (61, None, Some(full_attack), 0, true),
        (58, None, Some(off), 0, false),
    ] {
        let mut events = vec![cc(2, 7, marker)];
        events.extend(input);
        let (reports, stats) = run(&events);
        let mut expected: Vec<_> = report.into_iter().collect();
        expected.push(cc(21, 119, marker));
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
}
