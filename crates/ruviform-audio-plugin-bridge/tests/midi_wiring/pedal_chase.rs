//! Single-key MIDI 1 damper oracle. Only the test instrument knows the
//! voice law; the production node schedules events and returns stereo PCM.
//! These are native in-process plugin tests, not CLAP/VST3/physical MIDI.
use super::pcm_probe::{PcmPlayer, ProbeVoice};
use super::*;

type Player = PcmPlayer<DamperVoice>;

#[derive(Copy, Clone, PartialEq, Eq, Default)]
enum Voice {
    #[default]
    Silent,
    KeyDown,
    PedalHeld,
}

#[derive(Default)]
struct DamperVoice {
    voice: Voice,
    pedal_down: bool,
    unrelated_reset: bool,
    attacks: f32,
    pressure: u8,
}

impl DamperVoice {
    // Right-channel impulses expose duplicate attacks and the pedal state
    // at each attack. Left is the sustained voice, with *no* release tail.
    fn apply(&mut self, midi: MidiEvent) -> f32 {
        let id = (midi.group.get(), midi.channel.get());
        if id != (0, 0) {
            if let MidiKind::ControlChange { controller, value } = midi.kind {
                self.unrelated_reset |= matches!(controller.get(), 120 | 121 | 123)
                    || (controller.get() == 64 && MidiValue::as_u7(value) < 64);
            }
            return 0.0;
        }
        match midi.kind {
            MidiKind::NoteOn { key, .. } | MidiKind::NoteOff { key, .. } if key.get() == 60 => {
                if midi.effective_note_state() == Some(true) {
                    self.voice = Voice::KeyDown;
                    self.pressure = 0;
                    return if self.pedal_down { 1.25 } else { 1.0 };
                }
                self.release_key();
            }
            MidiKind::PolyPressure { key, pressure }
                if key.get() == 60 && self.voice != Voice::Silent =>
            {
                self.pressure = MidiValue::as_u7(pressure);
            }
            MidiKind::ControlChange { controller, value } if controller.get() == 64 => {
                self.pedal_down = MidiValue::as_u7(value) >= 64;
                if !self.pedal_down && self.voice == Voice::PedalHeld {
                    self.voice = Voice::Silent;
                }
            }
            MidiKind::ControlChange { controller, .. } => match controller.get() {
                120 => self.voice = Voice::Silent,
                121 => {
                    self.pedal_down = false;
                    if self.voice == Voice::PedalHeld {
                        self.voice = Voice::Silent;
                    }
                }
                123 => self.release_key(),
                _ => {}
            },
            _ => {}
        }
        0.0
    }

    fn release_key(&mut self) {
        self.voice = if self.pedal_down && self.voice != Voice::Silent {
            Voice::PedalHeld
        } else {
            Voice::Silent
        };
    }
}

impl ProbeVoice for DamperVoice {
    fn midi(&mut self, midi: MidiEvent) {
        let added = self.apply(midi);
        self.attacks += added;
    }
    fn pcm(&mut self) -> [f32; 2] {
        [
            if self.unrelated_reset {
                -1.0
            } else if self.voice == Voice::Silent {
                0.0
            } else {
                0.5 + f32::from(self.pressure) / 512.0
            },
            std::mem::take(&mut self.attacks),
        ]
    }
}

fn score(down: u8, release: u64) -> [(u64, u64, EventKind); 4] {
    [
        (10, 0, me(note_on(60))),
        (20, 1, me(cc(64, down))),
        (30, 2, me(note_off(60))),
        (release, 3, me(cc(64, 63))),
    ]
}

fn assert_voice(pcm: &[f32], sounding: std::ops::Range<usize>) {
    for (i, &value) in pcm.iter().enumerate() {
        assert_eq!(
            value.to_bits(),
            (if sounding.contains(&i) { 0.5_f32 } else { 0.0 }).to_bits(),
            "voice at sample {i}"
        );
    }
}

fn assert_attacks(pulses: &[f32], offsets: &[usize]) {
    let actual: Vec<_> = pulses
        .iter()
        .enumerate()
        .filter(|(_, p)| **p != 0.0)
        .map(|(i, &p)| (i, p))
        .collect();
    assert_eq!(
        actual.len(),
        offsets.len(),
        "unexpected attacks: {actual:?}"
    );
    for ((frame, pulse), expected) in actual.into_iter().zip(offsets) {
        assert_eq!(frame, *expected);
        assert!(
            [1.0_f32.to_bits(), 1.25_f32.to_bits()].contains(&pulse.to_bits()),
            "multiple attacks in sample {frame}: {pulse}"
        );
    }
}

#[test]
fn seek_restores_only_a_damper_held_note_and_the_pedal_up_silences_it() {
    for (down, sustains) in [(63, false), (64, true), (127, true)] {
        let mut player = Player::new(&score(down, 60));
        let [voice, attacks] = player.block(128, false);
        assert_voice(&voice, 10..if sustains { 60 } else { 30 });
        assert_attacks(&attacks, &[10]);

        player.seek(40);
        let [voice, attacks] = player.block(128, true);
        assert_voice(&voice, 0..if sustains { 20 } else { 0 });
        assert_attacks(&attacks, if sustains { &[0] } else { &[] });

        player.seek(61);
        let [voice, attacks] = player.block(128, true);
        assert_voice(&voice, 0..0);
        assert_attacks(&attacks, &[]);
    }
}

#[test]
fn loop_restores_held_note_once_per_lap_and_seek_then_stop_silences_it() {
    let mut player = Player::new(&score(64, 60));
    player.block(128, false);
    player.request(TransportCommand::SetLoop(MediaRange::new(
        MediaTime::new(40, base()),
        MediaDuration::new(128, base()),
    )));
    player.seek(40);
    for _ in 0..3 {
        let [voice, attacks] = player.block(128, true);
        assert_voice(&voice, 0..20);
        assert_attacks(&attacks, &[0]);
    }

    let mut player = Player::new(&score(64, 220));
    player.block(256, false); // ends silent, so sticky device state cannot fake a successful seek
    player.seek(40);
    let [voice, attacks] = player.block(128, true);
    assert_voice(&voice, 0..128);
    assert_attacks(&attacks, &[0]);
    player.request(TransportCommand::Stop);
    let [voice, attacks] = player.block(128, true);
    assert_voice(&voice, 0..0);
    assert_attacks(&attacks, &[]);
}

#[test]
fn authored_order_at_equal_ticks_determines_whether_the_released_voice_is_chased() {
    for (first, second, sustains) in [
        (cc(64, 64), note_off(60), true),
        (note_off(60), cc(64, 64), false),
    ] {
        let mut player = Player::new(&[
            (10, 0, me(note_on(60))),
            (30, 1, me(first)),
            (30, 2, me(second)),
            (60, 3, me(cc(64, 0))),
        ]);
        let [voice, _] = player.block(128, false);
        assert_voice(&voice, 10..if sustains { 60 } else { 30 });
        player.seek(40);
        let [voice, attacks] = player.block(128, true);
        assert_voice(&voice, 0..if sustains { 20 } else { 0 });
        assert_attacks(&attacks, if sustains { &[0] } else { &[] });
    }
}

#[test]
fn authored_pedal_up_and_key_events_keep_source_order_at_equal_offsets() {
    for is_attack in [false, true] {
        for up_first in [false, true] {
            let key = if is_attack { note_on(60) } else { note_off(60) };
            let up = cc(64, 0);
            let (first, second) = if up_first { (up, key) } else { (key, up) };
            let mut entries = vec![(10, 0, me(note_on(60))), (20, 1, me(cc(64, 64)))];
            if is_attack {
                entries.push((30, 2, me(note_off(60))));
            }
            entries.extend([
                (60, 3, me(first)),
                (60, 4, me(second)),
                (80, 5, me(note_off(60))),
            ]);
            let mut player = Player::new(&entries);
            player.block(128, false);
            player.seek(40);
            let [voice, attacks] = player.block(128, true);
            assert_voice(&voice, 0..if is_attack { 40 } else { 20 });
            if is_attack {
                assert_attacks(&attacks, &[0, 20]);
                // A genuine attack hears the current pedal setting; if both
                // events are reversed the voice is still audible but this
                // second signature changes.
                assert_eq!(
                    attacks[20].to_bits(),
                    (if up_first { 1.0_f32 } else { 1.25 }).to_bits()
                );
            } else {
                assert_attacks(&attacks, &[0]);
                // Both note-off orders lead to silence. Inspect the actual
                // received event pair as well, not only that common output.
                assert_eq!(player.at(20), [first, second]);
            }
        }
    }
}

#[test]
fn held_voice_keeps_its_expression_until_pedal_up() {
    let expression = MidiEvent {
        kind: MidiKind::PolyPressure {
            key: NoteKey::new(60).unwrap(),
            pressure: MidiValue::from_u7(50),
        },
        ..note_on(60)
    };
    let mut player = Player::new(&[
        (10, 0, me(note_on(60))),
        (15, 1, me(expression)),
        (20, 2, me(cc(64, 127))),
        (30, 3, me(note_off(60))),
        (60, 4, me(cc(64, 0))),
    ]);
    player.block(128, false);
    player.seek(40);
    let [voice, attacks] = player.block(128, true);
    assert!(
        voice[..20]
            .iter()
            .all(|v| v.to_bits() == (0.5_f32 + 50.0 / 512.0).to_bits())
    );
    assert!(voice[20..].iter().all(|v| v.to_bits() == 0));
    assert_attacks(&attacks, &[0]);
}
