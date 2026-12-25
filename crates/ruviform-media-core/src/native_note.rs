use crate::{MidiChannel, NOTE_LEDGER_CAPACITY, NoteId, NoteKey};

/// One concrete native note within a single instance and activation.
/// Wildcards are not targets; adapters must handle them separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NativeNoteTarget {
    /// Concrete port, independent of MIDI group.
    pub port: u16,
    /// Concrete channel.
    pub channel: MidiChannel,
    /// Concrete key.
    pub key: NoteKey,
    /// Nonnegative supplier ID scoped to this port. `None` matches only
    /// an unidentified note. Adapters check their own ABI ranges.
    pub note_id: Option<NoteId>,
}

/// Explicit native note actions, independent of MIDI 1.0 zero-velocity
/// conventions. Neither a voice-end notification nor a choke is an `Off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeNoteEvent {
    /// Start or retrigger the addressed note.
    On {
        /// Exact target of the attack.
        target: NativeNoteTarget,
        /// Canonical attack velocity. Zero is still an attack.
        velocity: u32,
    },
    /// Release the addressed note.
    Off {
        /// Exact target of the release.
        target: NativeNoteTarget,
        /// Canonical release velocity.
        velocity: u32,
    },
}

/// Native note state for a single instance and activation.
///
/// Keep separate ledgers for distinct suppliers and activations. This
/// ledger neither assigns IDs nor sends events to an endpoint.
///
/// **RT contract:** all operations are allocation-free and scan at most
/// a fixed number of times over [`NOTE_LEDGER_CAPACITY`] slots.
pub struct NativeNoteLedger {
    slots: [Option<NativeNoteTarget>; NOTE_LEDGER_CAPACITY],
}

impl Default for NativeNoteLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeNoteLedger {
    /// Creates an empty ledger.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; NOTE_LEDGER_CAPACITY],
        }
    }

    /// Number of distinct active targets.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// Whether this exact target is active, including its port and ID.
    #[must_use]
    pub fn is_active(&self, target: NativeNoteTarget) -> bool {
        self.slots.contains(&Some(target))
    }

    fn attack_slot(&self, target: NativeNoteTarget) -> Option<usize> {
        self.slots
            .iter()
            .position(|&slot| slot == Some(target))
            .or_else(|| self.slots.iter().position(Option::is_none))
    }

    /// Checks capacity before delivery, without reserving a slot.
    /// Only a new attack on a full ledger is refused. This does not
    /// check whether an endpoint supports the event.
    #[must_use]
    pub fn can_accept(&self, event: &NativeNoteEvent) -> bool {
        match *event {
            NativeNoteEvent::On { target, .. } => self.attack_slot(target).is_some(),
            NativeNoteEvent::Off { .. } => true,
        }
    }

    /// Records a delivered event. Check [`Self::can_accept`] before
    /// delivery and do not change the ledger between the check and feed.
    ///
    /// Returns `false` on capacity refusal, leaving all targets intact.
    /// Retriggers reuse the existing slot; releasing an inactive target
    /// is an accepted no-op. Velocity never determines the action.
    #[must_use]
    pub fn feed(&mut self, event: &NativeNoteEvent) -> bool {
        match *event {
            NativeNoteEvent::On { target, .. } => {
                let Some(index) = self.attack_slot(target) else {
                    return false;
                };
                self.slots[index] = Some(target);
            }
            NativeNoteEvent::Off { target, .. } => {
                if let Some(index) = self.slots.iter().position(|&slot| slot == Some(target)) {
                    self.slots[index] = None;
                }
            }
        }
        true
    }

    /// Writes exact-target releases with zero velocity and returns the
    /// number written. Only those targets are cleared; call again for
    /// any remainder. The caller owns delivery of the written releases.
    #[must_use]
    pub fn release_all(&mut self, out: &mut [NativeNoteEvent]) -> usize {
        let mut written = 0;
        for slot in &mut self.slots {
            if written == out.len() {
                break;
            }
            if let Some(target) = slot.take() {
                out[written] = NativeNoteEvent::Off {
                    target,
                    velocity: 0,
                };
                written += 1;
            }
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: Option<u32>) -> NativeNoteTarget {
        NativeNoteTarget {
            port: 0,
            channel: MidiChannel::new(0).unwrap(),
            key: NoteKey::new(60).unwrap(),
            note_id: id.map(NoteId),
        }
    }

    fn on(target: NativeNoteTarget) -> NativeNoteEvent {
        NativeNoteEvent::On {
            target,
            velocity: 0,
        }
    }

    fn off(target: NativeNoteTarget) -> NativeNoteEvent {
        NativeNoteEvent::Off {
            target,
            velocity: 0,
        }
    }

    #[test]
    fn zero_attacks_and_releases_are_independent_in_both_orders() {
        let a = target(Some(7));
        let b = target(Some(8));
        let plain = target(None);
        for order in [[plain, a, b], [b, a, plain]] {
            let mut ledger = NativeNoteLedger::new();
            for note in order {
                assert!(ledger.feed(&on(note)));
            }
            assert_eq!(ledger.active_count(), 3);
            for (i, note) in order.into_iter().enumerate() {
                assert!(ledger.is_active(note));
                assert!(ledger.feed(&NativeNoteEvent::Off {
                    target: note,
                    velocity: u32::MAX
                }));
                assert!(!ledger.is_active(note));
                assert_eq!(ledger.active_count(), 2 - i);
            }
        }
    }

    #[test]
    fn retrigger_reuses_only_the_exact_target_even_after_a_hole() {
        let a = target(Some(0));
        let b = NativeNoteTarget { port: 1, ..a };
        let mut ledger = NativeNoteLedger::new();
        assert!(ledger.feed(&on(a)));
        assert!(ledger.feed(&on(b)));
        assert!(ledger.feed(&off(a)));
        assert!(ledger.is_active(b));
        assert!(ledger.feed(&NativeNoteEvent::On {
            target: b,
            velocity: u32::MAX
        }));
        assert_eq!(ledger.active_count(), 1);
        assert!(ledger.feed(&off(b)));
        assert_eq!(ledger.active_count(), 0);
    }

    #[test]
    fn full_ledger_refuses_only_new_attacks_without_eviction() {
        let mut ledger = NativeNoteLedger::new();
        let notes: [_; NOTE_LEDGER_CAPACITY] =
            core::array::from_fn(|i| target(Some(u32::try_from(i).unwrap())));
        for note in notes {
            assert!(ledger.can_accept(&on(note)));
            assert!(ledger.feed(&on(note)));
        }
        let extra = target(None);
        assert!(!ledger.can_accept(&on(extra)));
        assert!(!ledger.feed(&on(extra)));
        assert!(ledger.can_accept(&off(extra)));
        assert!(ledger.feed(&off(extra)));
        assert!(!ledger.is_active(extra));
        assert_eq!(ledger.active_count(), NOTE_LEDGER_CAPACITY);
        assert!(notes.iter().all(|&note| ledger.is_active(note)));
        assert!(ledger.can_accept(&on(notes[0])));
        assert!(ledger.feed(&on(notes[0])));
        assert!(ledger.can_accept(&off(notes[0])));
        assert!(ledger.feed(&off(notes[0])));
        assert!(ledger.can_accept(&on(extra)));
        assert!(ledger.feed(&on(extra)));
        assert_eq!(ledger.active_count(), NOTE_LEDGER_CAPACITY);
    }

    #[test]
    fn short_drains_preserve_every_unwritten_target() {
        let notes = [
            target(None),
            target(Some(7)),
            NativeNoteTarget {
                port: 1,
                ..target(Some(8))
            },
        ];
        let mut ledger = NativeNoteLedger::new();
        for note in notes {
            assert!(ledger.feed(&on(note)));
        }
        assert_eq!(ledger.release_all(&mut []), 0);
        assert_eq!(ledger.active_count(), 3);
        let sentinel = on(target(None));
        let mut out = [sentinel; 4];
        assert_eq!(ledger.release_all(&mut out[..2]), 2);
        assert_eq!(ledger.active_count(), 1);
        for note in notes {
            assert_eq!(ledger.is_active(note), !out[..2].contains(&off(note)));
        }
        assert_eq!(ledger.release_all(&mut out[2..]), 1);
        assert_eq!(ledger.active_count(), 0);
        assert!(notes.iter().all(|&note| out[..3].contains(&off(note))));
        assert_eq!(out[3], sentinel);
        assert_eq!(ledger.release_all(&mut out), 0);
    }

    #[test]
    fn rt_native_ledger_no_alloc() {
        let mut ledger = NativeNoteLedger::new();
        let mut out = [off(target(None)); NOTE_LEDGER_CAPACITY];
        let note = target(Some(u32::MAX));
        assert_no_alloc::assert_no_alloc(|| {
            assert!(ledger.can_accept(&on(note)));
            assert!(ledger.feed(&on(note)));
            assert!(ledger.is_active(note));
            assert!(ledger.feed(&off(note)));
            for port in 0..u16::try_from(NOTE_LEDGER_CAPACITY).unwrap() {
                assert!(ledger.feed(&on(NativeNoteTarget { port, ..note })));
            }
            assert!(!ledger.feed(&on(target(None))));
            assert_eq!(ledger.release_all(&mut out), NOTE_LEDGER_CAPACITY);
            assert_eq!(ledger.active_count(), 0);
        });
        assert!(out.contains(&off(note)));
    }
}
