//! Complete MIDI 1.0 live messages. No implicit transport or tempo policy.
use crate::{MidiEvent, TimedInputEvent};

/// MIDI Song Position Pointer, in units of six Timing Clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SongPosition14(u16);

impl SongPosition14 {
    /// Reject non-14-bit values. Pure, RT-suitable.
    #[must_use]
    pub const fn new(value: u16) -> Option<Self> {
        if value < 16384 {
            Some(Self(value))
        } else {
            None
        }
    }
    /// Unscaled pointer value.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
    /// Clock pulses since song start, not audio frames.
    #[must_use]
    pub const fn clock_pulses(self) -> u32 {
        self.0 as u32 * 6
    }
}

/// System messages without a fictitious channel.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidiSync1 {
    /// One pulse (24 per quarter note).
    Clock,
    /// Start at the beginning.
    Start,
    /// Continue at the current position.
    Continue,
    /// Stop transport.
    Stop,
    /// Song Position Pointer.
    SongPosition(SongPosition14),
}

/// One delivered short message, preserving arrival order across variants.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidiLive1 {
    /// Channel voice.
    Voice(MidiEvent),
    /// System sync.
    Sync(MidiSync1),
}

/// A voice or sync message with the input port's stamp.
pub type TimedMidiLive1 = TimedInputEvent<MidiLive1>;
