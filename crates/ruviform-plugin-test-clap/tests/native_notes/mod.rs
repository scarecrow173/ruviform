use std::process::Command;

use ruviform_audio_core::{PlanarBufferViewMut, SampleRate};
use ruviform_media_core::{
    MidiChannel, MidiEvent, MidiGroup, MidiKind, MidiValue, NativeNoteEvent, NativeNoteTarget,
    NoteId, NoteIdentity, NoteKey, NoteLedger,
};
use ruviform_plugin_clap::host::{L0Note, L0NoteDialect, L0NoteSession, TimedNote};
use ruviform_plugin_core::{EventLossStats, HostError, HostOutput, ProcessConfig, ProcessStatus};

use super::{FRAMES, FRAMES_U32, load_library};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const FLAG: &str = "RUVIFORM_RF2048_NATIVE";

fn run_child(name: &str, case: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(FLAG, case)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{case}: {stdout}\n{stderr}");
    let marker = format!("completed L0 note probe {case}");
    assert_eq!(
        stdout.lines().filter(|line| *line == marker).count(),
        1,
        "missing or duplicate L0 completion: {stdout}\n{stderr}"
    );
    println!("{marker}");
}

#[test]
#[should_panic(expected = "missing or duplicate L0 completion")]
fn zero_tests_is_not_execution() {
    run_child("nonexistent_native_probe", "raw");
}

fn target(id: Option<u32>) -> NativeNoteTarget {
    NativeNoteTarget {
        port: 0,
        channel: MidiChannel::new(0).unwrap(),
        key: NoteKey::new(60).unwrap(),
        note_id: id.map(NoteId),
    }
}

fn timed(note: L0Note) -> TimedNote {
    TimedNote {
        frame_offset: 7,
        note,
    }
}

fn on(id: Option<u32>, velocity: u32) -> TimedNote {
    timed(L0Note::Native(NativeNoteEvent::On {
        target: target(id),
        velocity,
    }))
}

fn off(id: Option<u32>) -> TimedNote {
    timed(L0Note::Native(NativeNoteEvent::Off {
        target: target(id),
        velocity: 0,
    }))
}

fn block(session: &mut L0NoteSession, notes: &[TimedNote], receipt: &[u8], expected: &[TimedNote]) {
    let mut left = [0.0; FRAMES];
    let mut right = [0.0; FRAMES];
    let mut channels = [&mut left[..], &mut right[..]];
    let mut view = PlanarBufferViewMut::new(&mut channels).unwrap();
    let result = assert_no_alloc::assert_no_alloc(|| {
        session.process(&[], &mut [HostOutput(&mut view)], FRAMES_U32, notes, None)
    });
    assert_ne!(result.status, ProcessStatus::Error);
    assert_eq!(session.reports(), expected);
    assert_eq!(
        &left[..receipt.len()],
        receipt.iter().copied().map(f32::from).collect::<Vec<_>>()
    );
    assert!(left[receipt.len()..].iter().all(|&v| v == 0.0));
}

fn native_state(session: &L0NoteSession, mask: u8) {
    let (sent, reported) = session.native_state().unwrap();
    for ledger in [sent, reported] {
        assert_eq!(ledger.active_count(), mask.count_ones() as usize);
        for (id, bit) in [(None, 1), (Some(7), 2), (Some(8), 4)] {
            assert_eq!(ledger.is_active(target(id)), mask & bit != 0);
        }
    }
}

fn raw(session: &mut L0NoteSession, release: u8) {
    let mut ledger = NoteLedger::new();
    let key = target(None).key;
    let channel = target(None).channel;
    let identity = NoteIdentity {
        group: MidiGroup::ZERO,
        channel,
        key,
        note_id: None,
    };
    for (bytes, receipt, active) in [
        ([0x90, 60, 127], [1, 1], true),
        (
            [release, 60, 0],
            [if release == 0x90 { 2 } else { 3 }, 0],
            false,
        ),
    ] {
        let input = [timed(L0Note::Midi1(bytes))];
        block(session, &input, &receipt, &input);
        let L0Note::Midi1([status, _, value]) = session.reports()[0].note else {
            panic!("missing raw report")
        };
        let velocity = MidiValue::from_u7(value);
        let kind = match status {
            0x90 => MidiKind::NoteOn { key, velocity },
            0x80 => MidiKind::NoteOff { key, velocity },
            _ => panic!("not a MIDI note"),
        };
        assert!(ledger.feed(&MidiEvent {
            group: MidiGroup::ZERO,
            channel,
            kind
        }));
        assert_eq!(ledger.is_active(identity), active);
    }
}

fn reject_blocks(session: &mut L0NoteSession, losses: &mut EventLossStats) {
    let valid = on(Some(7), 0);
    let outside = TimedNote {
        frame_offset: FRAMES_U32,
        ..valid
    };
    let earlier = TimedNote {
        frame_offset: 1,
        ..valid
    };
    let oversized = vec![valid; ruviform_plugin_core::wire::WIRE_MAX_EVENTS as usize + 1];
    for invalid in [
        &[valid, outside][..],
        &[valid, earlier],
        oversized.as_slice(),
    ] {
        assert_eq!(
            session
                .process(&[], &mut [], FRAMES_U32, invalid, None)
                .status,
            ProcessStatus::Error
        );
        losses.input_skipped += invalid.len() as u64;
        assert_eq!(session.event_loss_stats(), *losses);
        assert_eq!(session.reports(), []);
        native_state(session, 0);
    }
}

fn reject_mixed(
    session: &mut L0NoteSession,
    losses: &mut EventLossStats,
    mask: u8,
    foreign_id: Option<u32>,
) {
    let mixed = [on(foreign_id, 0), off(foreign_id)];
    // With both inputs rejected, the fixture emits the opposite ID mode
    // and four unsupported reports, then acknowledges its unchanged mask.
    block(session, &mixed, &[7, mask], &[]);
    native_state(session, mask);
    losses.input_skipped += 2;
    losses.output_skipped += 6;
    assert_eq!(session.event_loss_stats(), *losses);
}

fn typed_zero(session: &mut L0NoteSession, mut losses: EventLossStats) {
    let input = [on(None, 0)];
    block(session, &input, &[4, 1], &input);
    native_state(session, 1);
    assert_eq!(session.event_loss_stats(), losses);
    reject_mixed(session, &mut losses, 1, Some(7));
    let release = [off(None)];
    block(session, &release, &[6, 0], &release);
    native_state(session, 0);
    assert_eq!(session.event_loss_stats(), losses);
    block(session, &input, &[4, 1], &input);
    native_state(session, 1);
    assert_eq!(session.event_loss_stats(), losses);
}

#[test]
fn l0_roundtrip() {
    let Ok(case) = std::env::var(FLAG) else {
        for case in [
            "raw-zero",
            "raw-off",
            "typed-zero",
            "ids",
            "reverse",
            "reject",
            "midi-in",
            "midi-out",
        ] {
            run_child("native_notes::l0_roundtrip", case);
        }
        return;
    };
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
    let factories = load_library().factories();
    if matches!(case.as_str(), "midi-in" | "midi-out") {
        for dialect in [L0NoteDialect::Native, L0NoteDialect::NativeUnidentified] {
            assert!(matches!(
                factories[3].start_note_session(&config, dialect),
                Err(HostError::Unsupported)
            ));
        }
        factories[3]
            .start_note_session(&config, L0NoteDialect::Midi1)
            .unwrap();
        println!("\ncompleted L0 note probe {case}");
        return;
    }
    let dialect = if case.starts_with("raw") {
        L0NoteDialect::Midi1
    } else if case == "typed-zero" {
        L0NoteDialect::NativeUnidentified
    } else {
        L0NoteDialect::Native
    };
    let start = || factories[3].start_note_session(&config, dialect).unwrap();
    let mut session = start();
    let mut losses = EventLossStats {
        input_skipped: 0,
        output_skipped: 0,
        output_refused: 0,
    };
    match case.as_str() {
        "raw-zero" => raw(&mut session, 0x90),
        "raw-off" => raw(&mut session, 0x80),
        "typed-zero" => {
            typed_zero(&mut session, losses);
            drop(session);
            session = start();
            native_state(&session, 0);
        }
        "ids" | "reverse" => {
            let (first, second, remaining) = if case == "ids" { (7, 8, 4) } else { (8, 7, 2) };
            let input = [on(Some(7), 0), on(Some(8), u32::MAX)];
            block(&mut session, &input, &[4, 2, 5, 6], &input);
            native_state(&session, 6);
            assert_eq!(session.event_loss_stats(), losses);
            reject_mixed(&mut session, &mut losses, 6, None);
            for (id, mask) in [(first, remaining), (second, 0)] {
                let release = [off(Some(id))];
                block(&mut session, &release, &[6, mask], &release);
                native_state(&session, mask);
            }
        }
        "reject" => {
            assert!(matches!(
                factories[0].start_note_session(&config, dialect),
                Err(HostError::Unsupported)
            ));
            reject_blocks(&mut session, &mut losses);
            let valid = on(Some(7), 0);
            let invalid_port = timed(L0Note::Native(NativeNoteEvent::On {
                target: NativeNoteTarget {
                    port: 1,
                    ..target(Some(7))
                },
                velocity: 0,
            }));
            let input = [
                valid,
                off(None),
                timed(L0Note::Midi1([0x90, 60, 0])),
                invalid_port,
                on(Some(u32::MAX), 0),
            ];
            block(&mut session, &input, &[4, 2], &[valid]);
            native_state(&session, 2);
            losses.input_skipped += 4;
            assert_eq!(session.event_loss_stats(), losses);
            block(&mut session, &[], &[7, 2], &[]);
            native_state(&session, 2);
            losses.output_skipped = 6;
        }
        _ => panic!("unknown probe {case}"),
    }
    assert_eq!(session.event_loss_stats(), losses);
    println!("\ncompleted L0 note probe {case}");
}
