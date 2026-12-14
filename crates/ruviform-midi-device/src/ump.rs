//! Backend-independent UMP callback framing. This module does not open
//! endpoints or advertise UMP support on the default system backend.
//! A caller must supply complete, message-aligned packets for one port.

use ruviform_audio_core::{
    device::{DeviceError, DeviceResult},
    midi_input::MidiReadStats,
};
use ruviform_media_core::{MidiEvent, UmpDecoder, UmpEncode, UmpEncoder};

/// Preserves sender-clock markers in message order. They are not OS stamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Record {
    JrTimestamp(u16),
    Event(MidiEvent),
}

/// Observations for one callback, with no cumulative carry-over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct CallbackStats {
    /// Initialized prefix of the caller's output, including JR markers.
    pub written: usize,
    /// Event drops are distinct from unsupported packets and marker loss.
    pub midi: MidiReadStats,
    /// Non-timestamp utilities consumed by the decoder.
    pub utility: u64,
    /// Raw JR markers discarded because there was no output space.
    pub lost_timestamps: u64,
}

/// One stateful decoder per open input. No endpoint ID or clock is inferred.
#[derive(Default)]
pub struct PortDecoder {
    decoder: UmpDecoder,
}

impl PortDecoder {
    /// Forget dialects on disconnect/reopen; never retarget implicitly.
    pub const fn reset(&mut self) {
        self.decoder.reset();
    }

    /// Decode into bounded caller storage. Attribute and note are committed
    /// together or both counted as dropped. No partial packet carries across
    /// callbacks; a truncated tail counts once as unsupported.
    ///
    /// **RT contract:** no allocation or locks, linear in the supplied words.
    #[must_use]
    pub fn decode_callback(&mut self, words: &[u32], output: &mut [Record]) -> CallbackStats {
        let mut stats = CallbackStats::default();
        self.decoder.visit_messages(words, |_, packet| {
            stats.midi.unsupported += u64::from(packet.skipped);
            stats.utility += u64::from(packet.utility);
            if let Some(raw) = packet.timestamp {
                if let Some(slot) = output.get_mut(stats.written) {
                    *slot = Record::JrTimestamp(raw);
                    stats.written += 1;
                } else {
                    stats.lost_timestamps += 1;
                }
            }
            let events = packet.events();
            if events.len() > output.len() - stats.written {
                stats.midi.dropped += events.len() as u64;
                return;
            }
            for &event in events {
                output[stats.written] = Record::Event(event);
                stats.written += 1;
            }
        });
        stats
    }
}

/// Encode exactly one unscheduled MT 4 message. A standalone note attribute
/// needs correlated timing, so it cannot be saved for an unrelated send.
/// Returns unsupported for any input lacking a self-contained representation.
/// No OS endpoint is selected and no data is sent.
pub fn encode_immediate(event: &MidiEvent) -> DeviceResult<[u32; 2]> {
    match UmpEncoder::new().encode(event, 0) {
        UmpEncode::Packet { words } => Ok(words),
        _ => Err(DeviceError::Unsupported),
    }
}
