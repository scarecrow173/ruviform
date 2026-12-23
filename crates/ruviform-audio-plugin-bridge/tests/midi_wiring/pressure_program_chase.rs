//! Real `PluginNode` -> in-process test instrument -> stereo graph output.
//! No bank/preset fidelity, external MIDI endpoint or real ABI claim.
use super::pcm_probe::{PcmPlayer, ProbeVoice};
use super::*;
use ruviform_media_core::MidiProgram;

#[derive(Copy, Clone, Default)]
struct Sound {
    active: bool,
    patch: Option<u8>,
    pressure: Option<u8>,
}
#[derive(Copy, Clone, Default)]
struct Channel {
    patch: Option<u8>,
    pressure: Option<u8>,
    keys: [Sound; 2],
}
#[derive(Default)]
struct Instrument {
    channels: [Channel; 2],
}
type Player = PcmPlayer<Instrument>;

// Independent two-key instrument. Program is latched at attack; channel
// pressure is live; poly pressure addressed to a silent key is ignored.
impl ProbeVoice for Instrument {
    fn midi(&mut self, m: MidiEvent) {
        if m.group != MidiGroup::ZERO {
            return;
        }
        let Some(ch) = self.channels.get_mut(usize::from(m.channel.get())) else {
            return;
        };
        let slot = |k: NoteKey| usize::from(k.get().wrapping_sub(60));
        match m.kind {
            MidiKind::ProgramChange { program } => ch.patch = Some(program.get()),
            MidiKind::ChannelPressure { pressure } => {
                ch.pressure = Some(MidiValue::as_u7(pressure));
            }
            MidiKind::NoteOn { key, .. } | MidiKind::NoteOff { key, .. } => {
                if let Some(voice) = ch.keys.get_mut(slot(key)) {
                    *voice = Sound {
                        active: m.effective_note_state() == Some(true),
                        patch: ch.patch,
                        pressure: None,
                    };
                }
            }
            MidiKind::PolyPressure { key, pressure } => {
                if let Some(voice) = ch.keys.get_mut(slot(key))
                    && voice.active
                {
                    voice.pressure = Some(MidiValue::as_u7(pressure));
                }
            }
            _ => {}
        }
    }
    fn pcm(&mut self) -> [f32; 2] {
        self.channels.map(|ch| {
            let Some(v) = ch.keys.into_iter().find(|k| k.active) else {
                return 0.0;
            };
            let tag = |v: Option<u8>| v.map_or(0.0, |v| f32::from(v) + 1.0);
            // All codes fit exactly within a 24-bit f32 significand.
            (1.0 + tag(v.patch) * 65_536.0 + tag(ch.pressure) * 256.0 + tag(v.pressure))
                / 16_777_216.0
        })
    }
}
fn event(ch: u8, kind: MidiKind) -> MidiEvent {
    MidiEvent {
        group: MidiGroup::ZERO,
        channel: MidiChannel::new(ch).unwrap(),
        kind,
    }
}
fn pc(ch: u8, p: u8) -> MidiEvent {
    event(
        ch,
        MidiKind::ProgramChange {
            program: MidiProgram::new(p).unwrap(),
        },
    )
}
fn pressure(ch: u8, p: u8) -> MidiEvent {
    event(
        ch,
        MidiKind::ChannelPressure {
            pressure: MidiValue::from_u7(p),
        },
    )
}
fn poly(ch: u8, k: u8, p: u8) -> MidiEvent {
    event(
        ch,
        MidiKind::PolyPressure {
            key: NoteKey::new(k).unwrap(),
            pressure: MidiValue::from_u7(p),
        },
    )
}
fn off(ch: u8, k: u8) -> MidiEvent {
    MidiEvent {
        channel: MidiChannel::new(ch).unwrap(),
        ..note_off(k)
    }
}
fn once(events: &[MidiEvent], m: MidiEvent) -> usize {
    let mut matches = events.iter().enumerate().filter(|(_, e)| **e == m);
    let pos = matches
        .next()
        .unwrap_or_else(|| panic!("missing {m:?}: {events:?}"))
        .0;
    assert!(matches.next().is_none(), "duplicate {m:?}: {events:?}");
    pos
}

#[test]
fn seek_restores_pressure_for_each_current_voice_but_not_for_a_finished_or_retriggered_key() {
    let score = [
        (4, 0, me(pc(0, 0))),
        (4, 1, me(pc(1, 127))),
        (4, 2, me(pressure(0, 0))),
        (4, 3, me(pressure(1, 127))),
        (10, 4, me(note_on_ch(0, 60))),
        (10, 5, me(note_on_ch(1, 60))),
        (18, 6, me(poly(0, 60, 80))),
        (18, 7, me(poly(1, 60, 0))),
        (18, 8, me(poly(0, 61, 55))),
        (64, 9, me(off(1, 60))),
        (70, 10, me(off(0, 60))),
        (72, 11, me(note_on_ch(0, 60))),
        (90, 12, me(pc(0, 99))),
        (90, 13, me(pressure(0, 45))),
        (95, 14, me(poly(0, 60, 45))),
    ];
    let mut player = Player::new(&score);
    player.block(128, false);
    player.seek(40);
    let [a, b] = player.block(128, true);
    // ch0 patch0/channel pressure0/poly80, ch1 patch127/channel127/poly0.
    assert!(
        a[..24]
            .iter()
            .all(|&v| v.to_bits() == (65_874.0_f32 / 16_777_216.0).to_bits())
    );
    assert!(
        b[..24]
            .iter()
            .all(|&v| v.to_bits() == (8_421_378.0_f32 / 16_777_216.0).to_bits())
    );
    assert_eq!(b[24].to_bits(), 0);
    let e = player.at(0);
    for (ch, p, polyval) in [(0, 0, 80), (1, 127, 0)] {
        let attack = once(&e, note_on_ch(ch, 60));
        assert!(once(&e, pc(ch, p)) < attack);
        once(&e, pressure(ch, p));
        assert!(once(&e, poly(ch, 60, polyval)) > attack);
    }
    assert!(!e.contains(&poly(0, 61, 55)));
    player.seek(74);
    let [a, b] = player.block(128, true);
    assert_eq!(a[0].to_bits(), (65_793.0_f32 / 16_777_216.0).to_bits()); // no poly value on this new attack
    assert_eq!(b[0].to_bits(), 0);
    assert!(
        !player
            .at(0)
            .iter()
            .any(|m| matches!(m.kind, MidiKind::PolyPressure { .. }))
    );
}

#[test]
fn exact_program_changes_keep_authored_order_while_generated_attack_uses_final_patch_on_every_lap()
{
    let score = [
        (1, 0, me(pc(0, 7))),
        (10, 1, me(note_on(60))),
        (40, 2, me(pc(0, 17))),
        (40, 3, me(note_on(61))),
        (40, 4, me(pc(0, 27))),
        (40, 5, me(poly(0, 60, 12))),
        (100, 6, me(pc(0, 99))),
        (110, 7, me(off(0, 61))),
    ];
    let mut player = Player::new(&score);
    player.block(128, false);
    player.request(TransportCommand::SetLoop(MediaRange::new(
        MediaTime::new(40, base()),
        MediaDuration::new(128, base()),
    )));
    player.seek(40);
    for _ in 0..3 {
        let [voice, _] = player.block(128, true);
        // key60 (first slot) was generated at patch27 and then received poly12.
        assert_eq!(
            voice[0].to_bits(),
            (1_835_022.0_f32 / 16_777_216.0).to_bits()
        );
        let e = player.at(0);
        let first = once(&e, pc(0, 17));
        let ordinary = once(&e, note_on(61));
        let last = once(&e, pc(0, 27));
        let generated = once(&e, note_on(60));
        assert!(first < ordinary && ordinary < last && last < generated);
        assert!(generated < once(&e, poly(0, 60, 12)));
        assert!(!e.contains(&pc(0, 7)) && !e.contains(&pc(1, 0)));
    }
    player.request(TransportCommand::Stop);
    let [left, right] = player.block(128, true);
    assert!(left.iter().chain(&right).all(|&x| x.to_bits() == 0));
    assert!(!player.at(0).iter().any(|m| matches!(
        m.kind,
        MidiKind::ProgramChange { .. }
            | MidiKind::ChannelPressure { .. }
            | MidiKind::PolyPressure { .. }
    )));
}

#[test]
fn replacing_plan_does_not_invent_a_program_or_any_pressure_for_missing_history() {
    let mut player = Player::new(&[
        (0, 0, me(pc(0, 127))),
        (0, 1, me(pressure(0, 0))),
        (10, 2, me(note_on(60))),
        (20, 3, me(poly(0, 60, 64))),
    ]);
    player.block(128, false);
    player.replace(&[(10, 0, me(note_on_ch(1, 61)))]);
    player.seek(40);
    let [left, right] = player.block(128, true);
    assert_eq!(left[0].to_bits(), 0);
    assert_eq!(right[0].to_bits(), (1.0_f32 / 16_777_216.0).to_bits()); // ch1 has no instrument history either
    let e = player.at(0);
    once(&e, note_on_ch(1, 61));
    assert!(!e.iter().any(|m| matches!(
        m.kind,
        MidiKind::ProgramChange { .. }
            | MidiKind::ChannelPressure { .. }
            | MidiKind::PolyPressure { .. }
    )));
}

#[test]
fn landing_key_pressure_then_channel_pressure_reaches_the_reconstructed_voice_once() {
    let mut p = Player::new(&[
        (10, 0, me(note_on(60))),
        (40, 1, me(poly(0, 60, 50))),
        (40, 2, me(pressure(0, 90))),
        (60, 3, me(note_off(60))),
    ]);
    p.block(128, false);
    p.seek(40);
    let [left, right] = p.block(128, true);
    let expected = (1.0_f32 + 91.0 * 256.0 + 51.0) / 16_777_216.0;
    assert_eq!(left[0].to_bits(), expected.to_bits());
    assert_eq!(right[0].to_bits(), 0);
    let events = p.at(0);
    assert!(once(&events, note_on(60)) < once(&events, poly(0, 60, 50)));
    assert!(once(&events, poly(0, 60, 50)) < once(&events, pressure(0, 90)));
}
