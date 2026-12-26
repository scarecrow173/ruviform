//! Direct L0 note blocks. Neither the erased factory nor the L1 runner
//! can submit these packets to the legacy event encoder.

use clack_extensions::note_ports::{NoteDialects, NotePortInfoBuffer, PluginNotePorts};
use ruviform_media_core::{
    MidiChannel, NativeNoteEvent, NativeNoteLedger, NativeNoteTarget, NoteId, NoteKey,
};
use ruviform_plugin_core::EventLossStats;

use super::{
    ClapAudioPlugin, ClapControlPlugin, ClapMidiEvent, ClapPluginFactory, CoreEventSpace,
    ErasedAudioPlugin, ErasedControlPlugin, EventBuffer, HostError, HostInput, HostOutput,
    MAX_EVENTS_PER_BLOCK, MAX_INPUT_EVENTS, Match, NoteOffEvent, NoteOnEvent, ProcessConfig,
    ProcessContext, ProcessResult, ProcessStatus, TransportInfo, UnknownEvent, note_pckn, unit_f64,
    with_instance_mut,
};

/// The note dialect is fixed for an entire activation in both directions.
/// This keeps a raw key release from reaching an identified sibling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum L0NoteDialect {
    /// Every attack and release must carry a concrete supplier ID.
    Native,
    /// Only attacks and releases without an ID. CLAP encodes the release
    /// with `note_id = -1`: it releases **all** voices matching the concrete
    /// port, channel and key. Identified notes cannot share this activation.
    NativeUnidentified,
    /// Raw MIDI 1.0 note messages, including zero-velocity releases.
    Midi1,
}

impl L0NoteDialect {
    fn accepts_id(self, id: Option<NoteId>) -> bool {
        match (self, id) {
            (Self::Native, Some(NoteId(id))) => i32::try_from(id).is_ok(),
            (Self::NativeUnidentified, None) => true,
            _ => false,
        }
    }
}

/// Port-zero note payload on the direct, note-only L0 path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum L0Note {
    /// Both directions must use the activation's ID policy.
    Native(NativeNoteEvent),
    /// Status, key and velocity bytes. Only 8n and 9n are admitted.
    Midi1([u8; 3]),
}

/// A note at a sample offset relative to the current block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimedNote {
    /// Offset in frames, strictly less than the block length.
    pub frame_offset: u32,
    /// Unmodified dialect and note value.
    pub note: L0Note,
}

/// A single in-process CLAP activation. Create and drop on the main
/// thread. The audio face must drop first to return its processor.
pub struct L0NoteSession {
    audio: ClapAudioPlugin,
    _control: ClapControlPlugin,
    dialect: L0NoteDialect,
    sent: NativeNoteLedger,
    received: NativeNoteLedger,
    reports: Vec<TimedNote>,
    losses: EventLossStats,
    failed: bool,
}

impl ClapPluginFactory {
    /// Initializes and starts a bidirectional note-only instance. This
    /// non-RT operation requires port index zero in both directions.
    pub fn start_note_session(
        &self,
        config: &ProcessConfig,
        dialect: L0NoteDialect,
    ) -> Result<L0NoteSession, HostError> {
        let (mut control, mut audio) = self.faces();
        control.init()?;
        with_instance_mut(control.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_handle();
            let ports = handle
                .get_extension::<PluginNotePorts>()
                .ok_or(HostError::Unsupported)?;
            let required = match dialect {
                L0NoteDialect::Native | L0NoteDialect::NativeUnidentified => NoteDialects::CLAP,
                L0NoteDialect::Midi1 => NoteDialects::MIDI,
            };
            for input in [true, false] {
                if ports.count(&handle, input) == 0
                    || !ports
                        .get(&handle, 0, input, &mut NotePortInfoBuffer::new())
                        .is_some_and(|port| port.supported_dialects.contains(required))
                {
                    return Err(HostError::Unsupported);
                }
            }
            Ok(())
        })?;
        control
            .prepare_control(config)
            .map_err(HostError::Prepare)?;
        audio
            .prepare_audio(config, &mut ProcessContext::new())
            .map_err(HostError::Prepare)?;
        audio.start_processing()?;
        Ok(L0NoteSession {
            audio,
            _control: control,
            dialect,
            sent: NativeNoteLedger::new(),
            received: NativeNoteLedger::new(),
            reports: Vec::with_capacity(MAX_EVENTS_PER_BLOCK),
            losses: EventLossStats {
                input_skipped: 0,
                output_skipped: 0,
                output_refused: 0,
            },
            failed: false,
        })
    }
}

impl L0NoteSession {
    /// Process a sorted block without allocating. Invalid blocks are
    /// rejected before delivery. Unsupported individual notes are counted
    /// and skipped. Equal offsets retain caller order. A plugin error
    /// invalidates this activation because delivery is then uncertain.
    pub fn process(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        frames: u32,
        notes: &[TimedNote],
        transport: Option<TransportInfo>,
    ) -> ProcessResult {
        self.reports.clear();
        let count = usize::try_from(frames).unwrap_or(usize::MAX);
        if self.failed
            || !self.audio.valid_block(inputs, outputs, count)
            || notes.len() > MAX_INPUT_EVENTS
            || notes.last().is_some_and(|note| note.frame_offset >= frames)
            || !notes.is_sorted_by_key(|note| note.frame_offset)
        {
            self.losses.input_skipped =
                self.losses.input_skipped.saturating_add(notes.len() as u64);
            return ProcessResult::new(ProcessStatus::Error, ProcessResult::TAIL_NONE);
        }
        let buffer = &mut self.audio.input_events;
        buffer.clear();
        for note in notes {
            if !note.push(self.dialect, &mut self.sent, buffer) {
                self.losses.input_skipped = self.losses.input_skipped.saturating_add(1);
            }
        }
        let result = self.audio.render(inputs, outputs, count, transport);
        let output = &mut self.audio.output_events;
        self.losses.output_refused = self
            .losses
            .output_refused
            .saturating_add(output.take_refused());
        self.failed = result.status == ProcessStatus::Error;
        for event in output.iter() {
            let time = event.header().time();
            if !self.failed
                && time < frames
                && self
                    .reports
                    .last()
                    .is_none_or(|last| last.frame_offset <= time)
                && let Some(note) = decode(event, self.dialect)
                && self.reports.len() < MAX_EVENTS_PER_BLOCK
                && note.record(&mut self.received)
            {
                self.reports.push(TimedNote {
                    frame_offset: time,
                    note,
                });
            } else {
                self.losses.output_skipped = self.losses.output_skipped.saturating_add(1);
            }
        }
        result
    }

    /// Accepted reports from the last block, valid until the next call.
    #[must_use]
    pub fn reports(&self) -> &[TimedNote] {
        &self.reports
    }

    /// Cumulative losses for this activation.
    #[must_use]
    pub fn event_loss_stats(&self) -> EventLossStats {
        self.losses
    }

    /// Host-supplied and plugin-supplied native targets, respectively.
    /// No state is claimed after a processing failure or for raw MIDI.
    #[must_use]
    pub fn native_state(&self) -> Option<(&NativeNoteLedger, &NativeNoteLedger)> {
        (!self.failed && self.dialect != L0NoteDialect::Midi1)
            .then_some((&self.sent, &self.received))
    }
}

impl L0Note {
    fn record(self, ledger: &mut NativeNoteLedger) -> bool {
        match self {
            Self::Native(event) => ledger.feed(&event),
            Self::Midi1(_) => true,
        }
    }
}

fn raw_note([status, key, velocity]: [u8; 3]) -> bool {
    matches!(status, 0x80..=0x9f) && key < 128 && velocity < 128
}

impl TimedNote {
    fn push(
        self,
        dialect: L0NoteDialect,
        ledger: &mut NativeNoteLedger,
        buffer: &mut EventBuffer,
    ) -> bool {
        let time = self.frame_offset;
        match (dialect, self.note) {
            (L0NoteDialect::Midi1, L0Note::Midi1(bytes)) if raw_note(bytes) => {
                buffer.push(&ClapMidiEvent::new(time, 0, bytes));
            }
            (_, L0Note::Native(event)) => {
                let (target, velocity, on) = match event {
                    NativeNoteEvent::On { target, velocity } => (target, velocity, true),
                    NativeNoteEvent::Off { target, velocity } => (target, velocity, false),
                    _ => return false,
                };
                if target.port != 0
                    || !dialect.accepts_id(target.note_id)
                    || !ledger.can_accept(&event)
                {
                    return false;
                }
                let mut pckn = note_pckn(target.channel.get(), target.key.get());
                if let Some(NoteId(id)) = target.note_id {
                    pckn.note_id = Match::Specific(id);
                }
                if on {
                    buffer.push(&NoteOnEvent::new(time, pckn, unit_f64(velocity)));
                } else {
                    buffer.push(&NoteOffEvent::new(time, pckn, unit_f64(velocity)));
                }
                return ledger.feed(&event);
            }
            _ => return false,
        }
        true
    }
}

fn decode(event: &UnknownEvent, dialect: L0NoteDialect) -> Option<L0Note> {
    let (raw, on) = match (dialect, event.as_core_event()?) {
        (L0NoteDialect::Midi1, CoreEventSpace::Midi(note))
            if note.port_index() == 0 && raw_note(note.data()) =>
        {
            return Some(L0Note::Midi1(note.data()));
        }
        (_, CoreEventSpace::NoteOn(note)) => (note.as_raw(), true),
        (_, CoreEventSpace::NoteOff(note)) => (note.as_raw(), false),
        _ => return None,
    };
    if raw.port_index != 0 || !(0.0..=1.0).contains(&raw.velocity) {
        return None;
    }
    let target = NativeNoteTarget {
        port: 0,
        channel: MidiChannel::new(u8::try_from(raw.channel).ok()?).ok()?,
        key: NoteKey::new(u8::try_from(raw.key).ok()?).ok()?,
        note_id: match raw.note_id {
            -1 => None,
            id => Some(NoteId(u32::try_from(id).ok()?)),
        },
    };
    if !dialect.accepts_id(target.note_id) {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let velocity = (raw.velocity * f64::from(u32::MAX)).round() as u32;
    Some(L0Note::Native(if on {
        NativeNoteEvent::On { target, velocity }
    } else {
        NativeNoteEvent::Off { target, velocity }
    }))
}

#[cfg(test)]
mod tests {
    use ruviform_media_core::NOTE_LEDGER_CAPACITY;

    use super::*;

    #[test]
    fn full_ledger_refuses_before_abi_and_reuses_released_slot() {
        let mut ledger = NativeNoteLedger::new();
        let mut buffer = EventBuffer::with_capacity(MAX_INPUT_EVENTS);
        let dialect = L0NoteDialect::Native;
        let target = |id| NativeNoteTarget {
            port: 0,
            channel: MidiChannel::new(15).unwrap(),
            key: NoteKey::new(127).unwrap(),
            note_id: Some(NoteId(id)),
        };
        let timed = |event| TimedNote {
            frame_offset: 7,
            note: L0Note::Native(event),
        };
        let attack = |id| {
            timed(NativeNoteEvent::On {
                target: target(id),
                velocity: 0,
            })
        };
        let release = timed(NativeNoteEvent::Off {
            target: target(0),
            velocity: 123_456_789,
        });
        let capacity = u32::try_from(NOTE_LEDGER_CAPACITY).unwrap();
        let last = attack(i32::MAX.unsigned_abs());
        assert_no_alloc::assert_no_alloc(|| {
            for id in 0..capacity {
                assert!(attack(id).push(dialect, &mut ledger, &mut buffer));
            }
            assert!(!last.push(dialect, &mut ledger, &mut buffer));
            assert_eq!(buffer.len(), capacity);
            assert!(release.push(dialect, &mut ledger, &mut buffer));
            assert!(last.push(dialect, &mut ledger, &mut buffer));
            assert_eq!(
                decode(buffer.get(capacity).unwrap(), dialect),
                Some(release.note)
            );
            assert_eq!(
                decode(buffer.get(capacity + 1).unwrap(), dialect),
                Some(last.note)
            );
        });
        assert!(!ledger.is_active(target(0)));
        assert!(ledger.is_active(target(1)));
        assert_eq!(ledger.active_count(), NOTE_LEDGER_CAPACITY);
    }
}
