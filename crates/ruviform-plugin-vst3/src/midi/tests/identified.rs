//! Direct VST3 ABI positive control for #1332. The fixture supplies IDs on
//! NoteOn/Off; it cannot be reached by inventing IDs from the v18 wire.
//! Uses the actual bridge COM event list and the SDK discriminated union.

use super::*;
use ruviform_media_core::{NoteExpressionKind, NoteExpressionValue, NoteId, NoteIdentity};
use vst3::Steinberg::Vst::{NoteExpressionTypeIDs_::kVibratoTypeID, NoteExpressionValueEvent};

#[derive(Default)]
struct Voice {
    key: Option<NoteIdentity>,
    active: bool,
    updates: u8,
    last: Option<MidiEvent>,
}

#[derive(Default)]
struct Receiver {
    voices: [Voice; 2],
    stale: usize,
    unsupported: usize,
    missing_id: usize,
}

impl Receiver {
    // Fixed fixture vocabulary: bus zero, one declared expression type
    // on channel three, no ID recycling within the observation window.
    #[expect(unsafe_code)]
    fn accept(&mut self, raw: &VstEvent, supports_vibrato: bool) {
        assert_eq!((raw.busIndex, raw.sampleOffset), (0, 4));
        if raw.r#type == enum_to_u16(kNoteExpressionValueEvent) {
            // The default adapter still lacks a voice binding at this seam.
            assert!(incoming_event(raw, 64).is_none());
            // SAFETY: discriminator checked, initialized by the fixture.
            let expr = unsafe { raw.__field0.noteExpressionValue };
            let Ok(id) = u32::try_from(expr.noteId).map(NoteId) else {
                self.missing_id += 1;
                return;
            };
            let Some(voice) = self
                .voices
                .iter_mut()
                .find(|v| v.active && v.key.is_some_and(|k| k.note_id == Some(id)))
            else {
                self.stale += 1;
                return;
            };
            let note = voice.key.unwrap();
            if !supports_vibrato
                || note.channel.get() != 3
                || expr.typeId != kVibratoTypeID
                || !(0.0..=1.0).contains(&expr.value)
            {
                self.unsupported += 1;
                return;
            }
            voice.last = Some(MidiEvent {
                group: note.group,
                channel: note.channel,
                kind: MidiKind::NoteExpression {
                    key: note.key,
                    note_id: Some(id),
                    kind: NoteExpressionKind::Vibrato,
                    value: NoteExpressionValue::new(expr.value).unwrap(),
                },
            });
            voice.updates += 1;
            return;
        }
        let on = raw.r#type == enum_to_u16(kNoteOnEvent);
        let id = if on {
            // SAFETY: checked NoteOn discriminator.
            unsafe { raw.__field0.noteOn.noteId }
        } else {
            assert_eq!(raw.r#type, enum_to_u16(kNoteOffEvent));
            // SAFETY: checked NoteOff discriminator.
            unsafe { raw.__field0.noteOff.noteId }
        };
        let Ok(id) = u32::try_from(id).map(NoteId) else {
            self.missing_id += 1;
            return;
        };
        let event = incoming_event(raw, 64).unwrap();
        let EventKind::Midi(midi) = event.kind() else {
            panic!()
        };
        let identity = NoteIdentity {
            note_id: Some(id),
            ..midi.note_identity().unwrap()
        };
        if on {
            assert!(
                self.voices
                    .iter()
                    .all(|v| v.key.is_none_or(|k| k.note_id != Some(id)))
            );
            let voice = self.voices.iter_mut().find(|v| v.key.is_none()).unwrap();
            voice.active = true;
            voice.key = Some(identity);
        } else {
            let voice = self
                .voices
                .iter_mut()
                .find(|v| v.active && v.key == Some(identity))
                .unwrap();
            voice.active = false;
        }
    }
}

fn on(id: i32) -> VstEvent {
    let mut event = vst_note_on(4, 3, 60, 1.0);
    event.__field0.noteOn.noteId = id;
    event
}

fn off(id: i32) -> VstEvent {
    let mut event = vst_note_off(4, 3, 60, 0.0);
    event.__field0.noteOff.noteId = id;
    event
}

fn expression(id: i32, ty: u32, value: f64) -> VstEvent {
    // Independent wire discriminator: kNoteExpressionValueEvent = 4.
    vst_shell(
        4,
        4,
        Event__type0 {
            noteExpressionValue: NoteExpressionValueEvent {
                typeId: ty,
                noteId: id,
                value,
            },
        },
    )
}

#[expect(unsafe_code)]
fn receive(events: &[VstEvent], supported: bool) -> Receiver {
    let list = ComWrapper::new(BridgeEventList::with_capacity());
    let com = list.to_com_ptr::<IEventList>().unwrap();
    for mut raw in events.iter().copied() {
        // SAFETY: live event list, initialized event, borrowed only in call.
        assert_eq!(unsafe { com.addEvent(&raw mut raw) }, kResultOk);
    }
    // SAFETY: live COM pointer retained through all reads.
    let n = unsafe { com.getEventCount() };
    assert_eq!(usize::try_from(n).unwrap(), events.len());
    let mut fixture = Receiver::default();
    for i in 0..n {
        let mut slot = core::mem::MaybeUninit::<VstEvent>::uninit();
        // SAFETY: in-range index; getEvent initializes the output on success.
        let raw = unsafe {
            assert_eq!(com.getEvent(i, slot.as_mut_ptr()), kResultOk);
            slot.assume_init()
        };
        fixture.accept(&raw, supported);
    }
    fixture
}

#[test]
fn direct_abi_same_frame_vibrato_targets_only_live_id_18() {
    // SDK kVibratoTypeID = 3, independent of the decoder constant.
    let events = [
        on(17),
        on(18),
        expression(18, 3, 0.25),
        off(18),
        expression(18, 3, 0.75),
    ];
    let result = receive(&events, true);
    let [first, second] = result.voices;
    assert!(first.active);
    assert_eq!((first.updates, first.last), (0, None));
    assert!(!second.active);
    assert_eq!(second.updates, 1);
    assert_eq!(
        second.last,
        Some(midi_event(MidiKind::NoteExpression {
            key: NoteKey::new(60).unwrap(),
            note_id: Some(NoteId(18)),
            kind: NoteExpressionKind::Vibrato,
            value: NoteExpressionValue::new(0.25).unwrap(),
        }))
    );
    assert_eq!(
        (result.stale, result.unsupported, result.missing_id),
        (1, 0, 0)
    );

    let disabled = receive(&events, false);
    assert_eq!((disabled.stale, disabled.unsupported), (1, 1));
    assert!(
        disabled
            .voices
            .iter()
            .all(|v| v.updates == 0 && v.last.is_none())
    );
}

#[test]
fn direct_abi_rejects_missing_unbound_or_unknown_expression_without_retargeting() {
    let result = receive(
        &[
            expression(18, 3, 0.75),
            on(-1),
            on(17),
            expression(-1, 3, 0.25),
            expression(18, 3, 0.25),
            expression(17, 999, 0.25),
            expression(17, 3, f64::NAN),
            expression(17, 3, 1.5),
        ],
        true,
    );
    assert_eq!(
        (result.stale, result.unsupported, result.missing_id),
        (2, 3, 2)
    );
    assert!(
        result
            .voices
            .iter()
            .all(|v| v.updates == 0 && v.last.is_none())
    );
}
