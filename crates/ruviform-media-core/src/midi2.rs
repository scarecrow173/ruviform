//! MIDI 2.0 / UMP vocabulary and contracts (Issue #317; contract:
//! `f0fccbd03243:docs/designs/issue-317-midi-2-ump-mpe-design.md`, decisions D2–D9).
//!
//! This module holds the product-neutral pieces that sit *above* the
//! wire bytes and *below* any OS backend or plugin ABI:
//!
//! - [`UmpDecoder`] — decodes UMP 32-bit words into canonical
//!   [`MidiEvent`]s with per-group MIDI 1.0/2.0 dialect tracking and
//!   counted defined skips. It is the single authority for the
//!   M2-104-UM v1.1.2 message-type/opcode table; adapters call it
//!   instead of re-implementing field extraction.
//! - [`MidiFeature`] — the feature identifiers shared by device-port
//!   and plugin-adapter capability declarations.
//! - [`MpeZone`]/[`ChannelSet`]/[`MpeAllocator`] — the bounded,
//!   deterministic MPE channel-allocation *mechanism*. Zone
//!   declaration, allocation timing and release timing are consumer
//!   policy; RF provides only this fixed-capacity allocator.
//! - [`transcode_to_midi1`] + [`MidiConversionReport`] — the opt-in
//!   explicit conversion boundary (MIDI 2.0-only vocabulary →
//!   MIDI 1.0-compatible events) with per-loss records, fidelity
//!   grading and defined truncation. It never runs on the delivery
//!   path implicitly.
//!
//! **RT contract:** every type is `Copy`/bounded and every function
//! is allocation-free pure integer work — decode, allocation and
//! transcode are all RT-suitable. `**RT contract:**` lines mark the
//! guaranteed scope per API.

use crate::midi::{
    MidiBankSelect, MidiChannel, MidiController, MidiController14, MidiControllerSpace, MidiEvent,
    MidiGroup, MidiKind, MidiProgram, MidiValue, NoteKey, PerNoteController,
};

// ---------------------------------------------------------------------------
// UMP decode (M2-104-UM v1.1.2)
// ---------------------------------------------------------------------------

/// Maximum canonical events one [`UmpDecode`] can carry. A UMP packet
/// is at most 128 bits (4 words); the worst case — four MIDI 1.0
/// channel-voice messages, or two MIDI 2.0 note messages each carrying
/// an attribute — yields four events. Capacity 8 leaves headroom for
/// callers that hand a longer word slice to [`UmpDecoder::decode_packet`].
pub const UMP_DECODE_EVENT_CAPACITY: usize = 8;

/// Packet size in 32-bit words for each UMP message type — M2-104-UM
/// Table 4. Reserved message types keep their spec-defined sizes so a
/// decoder stays word-aligned even on traffic it cannot interpret.
const fn ump_word_count(mt: u8) -> usize {
    match mt {
        0x0..=0x2 | 0x6 | 0x7 => 1,
        0x3 | 0x4 | 0x8..=0xA => 2,
        0xB | 0xC => 3,
        _ => 4,
    }
}

/// The MIDI 1.0/2.0 channel-voice dialect a UMP group has settled into
/// (M2-104-UM §7.4: MT `0x2` and MT `0x4` must not mix within a group).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum GroupDialect {
    /// No channel-voice message seen yet for this group.
    Undetermined,
    /// MT `0x2` — MIDI 1.0 channel voice in UMP format.
    Midi1ChannelVoice,
    /// MT `0x4` — MIDI 2.0 channel voice.
    Midi2ChannelVoice,
}

/// The public view of a group's settled channel-voice dialect —
/// returned by [`UmpDecoder::group_dialect`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GroupDialectKind {
    /// No channel-voice message seen yet for this group.
    Undetermined,
    /// MT `0x2` — MIDI 1.0 channel voice in UMP format.
    Midi1ChannelVoice,
    /// MT `0x4` — MIDI 2.0 channel voice.
    Midi2ChannelVoice,
}

/// The result of decoding one UMP word slice — canonical events in
/// wire order plus transport-level observations.
///
/// Only `events[..event_count]` is meaningful; the tail is filler.
///
/// **RT contract:** RT-suitable — `Copy`-sized fixed buffer, no
/// allocation.
#[derive(Clone)]
pub struct UmpDecode {
    /// Decoded canonical events in wire order. A MIDI 2.0 note
    /// message with a non-`None` attribute type contributes its
    /// [`MidiKind::NoteAttribute`] event immediately before the note
    /// event (same timestamp — causal order attribute → note).
    pub events: [MidiEvent; UMP_DECODE_EVENT_CAPACITY],
    /// Number of valid entries in `events`.
    pub event_count: usize,
    /// The most recent UMP JR Timestamp utility message (status `0x2`)
    /// in this slice — raw 16-bit sender-clock ticks at `1/31250 s`.
    /// `None` when absent. Mapping this onto [`crate::InputStamp`] /
    /// [`crate::ClockDomainId`] is the backend's job and only allowed
    /// when the backend declares the timestamp's clock domain
    /// (design D7); the decoder never interprets it as a frame time.
    pub timestamp: Option<u16>,
    /// Utility messages consumed without producing events or skips —
    /// NOOP, JR Clock and jitter-reduction clockstamps (transport
    /// internals, not channel-voice events).
    pub utility: u32,
    /// Defined skips: recognized messages outside the canonical
    /// vocabulary — unsupported message type or opcode, reserved
    /// per-note controller index, mixed group dialect, malformed
    /// fields, or a truncated tail. Every skip is counted; nothing is
    /// silently dropped.
    pub skipped: u32,
}

impl Default for UmpDecode {
    fn default() -> Self {
        Self {
            events: [MidiEvent::PLACEHOLDER; UMP_DECODE_EVENT_CAPACITY],
            event_count: 0,
            timestamp: None,
            utility: 0,
            skipped: 0,
        }
    }
}

impl UmpDecode {
    /// The decoded events as a slice (`events[..event_count]`).
    ///
    /// **RT contract:** RT-suitable — `const`-equivalent slice view.
    #[must_use]
    pub fn events(&self) -> &[MidiEvent] {
        &self.events[..self.event_count]
    }
}

/// Whether `index` names a defined MIDI 2.0 Registered Per-Note
/// Controller — M2-104-UM Appendix A Table 22. Undefined registered
/// indices are Reserved and defined-skipped on decode.
const fn is_registered_per_note_controller(index: u8) -> bool {
    matches!(index, 1 | 2 | 3 | 7 | 8 | 10 | 11 | 70..=79 | 91..=95)
}

/// Whether `index` names a registered per-note controller whose
/// function has a MIDI 1.0 control-change analog — the lowering set
/// for [`transcode_to_midi1`]. Index `3` (Pitch 7.25) is spec-defined
/// but carries fixed-point pitch semantics, not a scaled value, so it
/// has no CC analog and is excluded.
const fn is_cc_mappable_per_note_controller(index: u8) -> bool {
    matches!(index, 1 | 2 | 7 | 8 | 10 | 11 | 70..=79 | 91..=95)
}

/// A stateful UMP word-stream decoder. It tracks the settled
/// channel-voice dialect of each of the 16 UMP groups so a group that
/// mixes MT `0x2` and MT `0x4` traffic is detected and defined-skipped
/// (M2-104-UM §7.4 forbids the mix).
///
/// One decoder serves one port/stream. Call [`Self::reset`] on
/// transport restart or device re-open so dialect state does not leak
/// across sessions.
///
/// **RT contract:** RT-suitable — `Copy`-sized state (16 bytes),
/// `decode_packet` is bounded pure integer work, no allocation.
#[derive(Clone)]
pub struct UmpDecoder {
    dialects: [GroupDialect; 16],
}

impl Default for UmpDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl UmpDecoder {
    /// A decoder with every group's dialect undetermined.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            dialects: [GroupDialect::Undetermined; 16],
        }
    }

    /// Clears per-group dialect state — call on transport restart or
    /// stream re-open.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn reset(&mut self) {
        self.dialects = [GroupDialect::Undetermined; 16];
    }

    /// The settled dialect of `group` (test/diagnostic visibility).
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn group_dialect(&self, group: u8) -> GroupDialectKind {
        // `Ord::min` is not const — clamp manually.
        let index = (if group > 15 { 15 } else { group }) as usize;
        match self.dialects[index] {
            GroupDialect::Undetermined => GroupDialectKind::Undetermined,
            GroupDialect::Midi1ChannelVoice => GroupDialectKind::Midi1ChannelVoice,
            GroupDialect::Midi2ChannelVoice => GroupDialectKind::Midi2ChannelVoice,
        }
    }

    /// Walk one message-aligned callback, decoding each UMP independently.
    /// The receiver observes the original words and their own utility/skip
    /// counters before the next message is decoded. An incomplete final
    /// message is delivered once as a skip; fragments are never retained.
    ///
    /// **RT contract:** bounded by the caller's word count; no allocation.
    /// The visitor must obey the caller's thread contract.
    pub fn visit_messages(&mut self, mut words: &[u32], mut visit: impl FnMut(&[u32], UmpDecode)) {
        while let Some(&first) = words.first() {
            let n = ump_word_count(first.to_be_bytes()[0] >> 4).min(words.len());
            let (packet, rest) = words.split_at(n);
            visit(packet, self.decode_packet(packet));
            words = rest;
        }
    }

    /// Decodes one UMP word slice into canonical events.
    ///
    /// Messages are self-delimiting by message type (Table 4 word
    /// counts); the walk stops at the first incomplete tail, counted
    /// as one skip. Pass one UMP packet per call — a CLAP `Midi2`
    /// event's 128-bit payload or a backend's packet buffer; longer
    /// streams are decoded packet-by-packet by the caller.
    ///
    /// **RT contract:** RT-suitable — bounded `O(words)` work, writes
    /// only into the fixed [`UmpDecode`] buffer, no allocation.
    pub fn decode_packet(&mut self, words: &[u32]) -> UmpDecode {
        let mut out = UmpDecode::default();
        let mut pos = 0usize;
        while pos < words.len() {
            let w0 = words[pos];
            let mt = (w0 >> 28) as u8;
            let count = ump_word_count(mt);
            if pos + count > words.len() {
                // Incomplete tail — defined skip, nothing else can be
                // trusted after it.
                out.skipped += 1;
                break;
            }
            match mt {
                0x0 => Self::decode_utility(w0, &mut out),
                0x2 => self.decode_midi1_cv(w0, &mut out),
                0x4 => self.decode_midi2_cv(w0, words[pos + 1], &mut out),
                // MT 0x1 system/common, MT 0x3/0x5 data (incl. SysEx),
                // MT 0xD flex data, MT 0xF UMP stream, and every
                // reserved MT: defined skip (Deferred vocabulary).
                _ => out.skipped += 1,
            }
            pos += count;
        }
        out
    }

    /// MT `0x0` Utility messages (32-bit): only the JR Timestamp
    /// (status `0x2`) is surfaced — the timestamp of the following
    /// message(s). NOOP / JR Clock / jitter-reduction clockstamps are
    /// transport internals counted under `utility`; undefined utility
    /// statuses are defined skips.
    fn decode_utility(w0: u32, out: &mut UmpDecode) {
        match (w0 >> 20) & 0xF {
            0x2 => out.timestamp = Some((w0 & 0xFFFF) as u16),
            0x0..=0x1 | 0x3..=0x4 => out.utility += 1,
            _ => out.skipped += 1,
        }
    }

    /// Admits a channel-voice message for `group` under `dialect`:
    /// first message settles the group's dialect; a later message of
    /// the other MT is a spec violation → defined skip.
    fn admit_group(&mut self, group: u8, dialect: GroupDialect, out: &mut UmpDecode) -> bool {
        let slot = &mut self.dialects[group as usize];
        match *slot {
            GroupDialect::Undetermined => {
                *slot = dialect;
                true
            }
            settled if settled == dialect => true,
            _ => {
                out.skipped += 1;
                false
            }
        }
    }

    /// Pushes one canonical event; returns `false` (counted skip) when
    /// the decode buffer is full.
    fn push_event(out: &mut UmpDecode, group: u8, channel: u8, kind: MidiKind) -> bool {
        if out.event_count >= UMP_DECODE_EVENT_CAPACITY {
            out.skipped += 1;
            return false;
        }
        let (Ok(group), Ok(channel)) = (MidiGroup::new(group), MidiChannel::new(channel)) else {
            // 4-bit fields are always in range — defensive only.
            out.skipped += 1;
            return false;
        };
        out.events[out.event_count] = MidiEvent {
            group,
            channel,
            kind,
        };
        out.event_count += 1;
        true
    }

    /// MT `0x2` — MIDI 1.0 Channel Voice in UMP format (32-bit word):
    /// `[MT:4][group:4][opcode:4][channel:4][r:1][d1:7][r:1][d2:7]`
    /// (M2-104-UM §7.3, Table 28). The opcode is the MIDI 1.0 status
    /// high nibble (`0x8`–`0xE`); `d1`/`d2` are the two 7-bit data
    /// bytes with reserved bits interleaved — ignored on read per
    /// §2.1.3. Two-byte messages (Program Change, Channel Pressure)
    /// carry their single data byte in `d1`; `d2` is ignored.
    fn decode_midi1_cv(&mut self, w0: u32, out: &mut UmpDecode) {
        let group = ((w0 >> 24) & 0xF) as u8;
        let opcode = ((w0 >> 20) & 0xF) as u8;
        let channel = ((w0 >> 16) & 0xF) as u8;
        let d1 = ((w0 >> 8) & 0x7F) as u8;
        let d2 = (w0 & 0x7F) as u8;
        if !(0x8..=0xE).contains(&opcode) {
            out.skipped += 1;
            return;
        }
        if !self.admit_group(group, GroupDialect::Midi1ChannelVoice, out) {
            return;
        }
        // `d1`/`d2` are masked to 7 bits, so the newtype constructors
        // below cannot fail — the `else` arms are defensive only.
        let kind = match opcode {
            0x8 | 0x9 => {
                let Ok(key) = NoteKey::new(d1) else {
                    out.skipped += 1;
                    return;
                };
                let velocity = MidiValue::from_u7(d2);
                if opcode == 0x8 {
                    MidiKind::NoteOff { key, velocity }
                } else {
                    MidiKind::NoteOn { key, velocity }
                }
            }
            0xA => {
                let Ok(key) = NoteKey::new(d1) else {
                    out.skipped += 1;
                    return;
                };
                MidiKind::PolyPressure {
                    key,
                    pressure: MidiValue::from_u7(d2),
                }
            }
            0xB => {
                let Ok(controller) = MidiController::new(d1) else {
                    out.skipped += 1;
                    return;
                };
                MidiKind::ControlChange {
                    controller,
                    value: MidiValue::from_u7(d2),
                }
            }
            0xC => {
                let Ok(program) = MidiProgram::new(d1) else {
                    out.skipped += 1;
                    return;
                };
                MidiKind::ProgramChange { program }
            }
            0xD => MidiKind::ChannelPressure {
                pressure: MidiValue::from_u7(d1),
            },
            0xE => {
                // Pitch bend: d1 = LSB, d2 = MSB → 14-bit
                // `0x2000`-centered → canonical `i32`.
                let raw = (u16::from(d2) << 7) | u16::from(d1);
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u14(raw),
                }
            }
            _ => {
                out.skipped += 1;
                return;
            }
        };
        Self::push_event(out, group, channel, kind);
    }

    /// MT `0x4` — MIDI 2.0 Channel Voice (64-bit): `w0` carries
    /// `[MT:4][group:4][opcode:4][channel:4][index:16]`, `w1` the
    /// 32-bit data field (M2-104-UM §7.4, Figures 45–68, Appendix F
    /// Table 30). Reserved index bits are ignored on read; undefined
    /// opcodes and undefined registered per-note controller indices
    /// are defined skips.
    // Opcode dispatch is one flat match over the wire table — splitting
    // it would scatter the layout documentation away from the fields.
    #[allow(clippy::too_many_lines)]
    fn decode_midi2_cv(&mut self, w0: u32, w1: u32, out: &mut UmpDecode) {
        let group = ((w0 >> 24) & 0xF) as u8;
        let opcode = ((w0 >> 20) & 0xF) as u8;
        let channel = ((w0 >> 16) & 0xF) as u8;
        // index16 = w0 & 0xFFFF, split per opcode below. Note-keyed
        // messages keep the note at bits 14..8; attribute type is the
        // low byte for Note On/Off only.
        let note = ((w0 >> 8) & 0x7F) as u8;
        let low = (w0 & 0xFF) as u8;
        let decoded = match opcode {
            // 0x0 Registered / 0x1 Assignable Per-Note Controller:
            // index16 = [r:1][note:7][ctrl:8].
            0x0 | 0x1 => {
                let space = if opcode == 0x0 {
                    MidiControllerSpace::Registered
                } else {
                    MidiControllerSpace::Assignable
                };
                if space == MidiControllerSpace::Registered
                    && !is_registered_per_note_controller(low)
                {
                    out.skipped += 1;
                    return;
                }
                let Ok(key) = NoteKey::new(note) else {
                    out.skipped += 1;
                    return;
                };
                Some((
                    MidiKind::PerNoteControlChange {
                        key,
                        controller: PerNoteController { space, index: low },
                        value: w1,
                    },
                    None,
                ))
            }
            // 0x2 Registered (RPN) / 0x3 Assignable (NRPN) Controller:
            // index16 = [r:1][bank:7][r:1][index:7] → 14-bit number.
            0x2 | 0x3 => {
                let bank = ((w0 >> 8) & 0x7F) as u16;
                let index = (w0 & 0x7F) as u16;
                let number = (bank << 7) | index;
                let Ok(number) = MidiController14::new(number) else {
                    out.skipped += 1;
                    return;
                };
                Some((
                    MidiKind::RegisteredController {
                        space: if opcode == 0x2 {
                            MidiControllerSpace::Registered
                        } else {
                            MidiControllerSpace::Assignable
                        },
                        number,
                        value: w1,
                    },
                    None,
                ))
            }
            // 0x6 Per-Note Pitch Bend: index16 = [r:1][note:7][r:8].
            0x6 => {
                let Ok(key) = NoteKey::new(note) else {
                    out.skipped += 1;
                    return;
                };
                Some((
                    MidiKind::PerNotePitchBend {
                        key,
                        value: MidiValue::bend_from_u32(w1),
                    },
                    None,
                ))
            }
            // 0x8 Note Off / 0x9 Note On: index16 = [r:1][note:7]
            // [attribute_type:8]; word1 = [velocity:16]
            // [attribute_data:16]. Attribute `0x00` (None) emits no
            // NoteAttribute event; reserved attribute types are carried
            // verbatim — interpretation is the consumer's.
            0x8 | 0x9 => {
                let Ok(key) = NoteKey::new(note) else {
                    out.skipped += 1;
                    return;
                };
                let attribute = (low != 0).then_some((low, (w1 & 0xFFFF) as u16));
                let velocity = MidiValue::from_u16((w1 >> 16) as u16);
                Some((
                    if opcode == 0x8 {
                        MidiKind::NoteOff { key, velocity }
                    } else {
                        MidiKind::NoteOn { key, velocity }
                    },
                    attribute,
                ))
            }
            // 0xA Poly Pressure: index16 = [r:1][note:7][r:8].
            0xA => {
                let Ok(key) = NoteKey::new(note) else {
                    out.skipped += 1;
                    return;
                };
                Some((MidiKind::PolyPressure { key, pressure: w1 }, None))
            }
            // 0xB Control Change: index16 = [r:1][ctrl:7][r:8].
            0xB => {
                let ctrl = ((w0 >> 8) & 0x7F) as u8;
                let Ok(controller) = MidiController::new(ctrl) else {
                    out.skipped += 1;
                    return;
                };
                Some((
                    MidiKind::ControlChange {
                        controller,
                        value: w1,
                    },
                    None,
                ))
            }
            // 0xC Program Change: index16 = [r:8][flags:7][B:1];
            // word1 = [r:8][program:7][r:1][bank_msb:7][r:1]
            // [bank_lsb:7]. Bank Valid (`B`) set → BankedProgramChange.
            0xC => {
                let program = ((w1 >> 24) & 0x7F) as u8;
                let Ok(program) = MidiProgram::new(program) else {
                    out.skipped += 1;
                    return;
                };
                if w0 & 1 == 0 {
                    Some((MidiKind::ProgramChange { program }, None))
                } else {
                    let msb = ((w1 >> 8) & 0x7F) as u8;
                    let lsb = (w1 & 0x7F) as u8;
                    let (Ok(msb), Ok(lsb)) = (MidiBankSelect::new(msb), MidiBankSelect::new(lsb))
                    else {
                        out.skipped += 1;
                        return;
                    };
                    Some((
                        MidiKind::BankedProgramChange {
                            program,
                            bank_msb: msb,
                            bank_lsb: lsb,
                        },
                        None,
                    ))
                }
            }
            // 0xD Channel Pressure: 32-bit data.
            0xD => Some((MidiKind::ChannelPressure { pressure: w1 }, None)),
            // 0xE Pitch Bend: 32-bit unsigned bipolar, `0x8000_0000`
            // center → canonical `i32`.
            0xE => Some((
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u32(w1),
                },
                None,
            )),
            // 0xF Per-Note Management: index16 = [r:1][note:7]
            // [r:6][D:1][S:1] — detach / reset flags.
            0xF => {
                let Ok(key) = NoteKey::new(note) else {
                    out.skipped += 1;
                    return;
                };
                Some((
                    MidiKind::PerNoteManagement {
                        key,
                        detach: w0 & 0x2 != 0,
                        reset: w0 & 0x1 != 0,
                    },
                    None,
                ))
            }
            // 0x4/0x5 Relative controllers, 0x7 Undefined, and any
            // value outside the masked nibble — defined skips
            // (Deferred vocabulary). `opcode` is masked to 4 bits, so
            // the named skips above cover every reachable value; the
            // wildcard keeps the match total over `u8`.
            _ => {
                out.skipped += 1;
                return;
            }
        };
        let Some((kind, attribute)) = decoded else {
            return;
        };
        if !self.admit_group(group, GroupDialect::Midi2ChannelVoice, out) {
            return;
        }
        // Attribute precedes its note at the same timestamp — causal
        // order attribute → note within the decode.
        let needed = if attribute.is_some() { 2 } else { 1 };
        if out.event_count + needed > UMP_DECODE_EVENT_CAPACITY {
            out.skipped += 1;
            return;
        }
        if let Some((attribute_type, data)) = attribute
            && let Ok(key) = NoteKey::new(note)
        {
            let _ = Self::push_event(
                out,
                group,
                channel,
                MidiKind::NoteAttribute {
                    key,
                    attribute_type,
                    data,
                },
            );
        }
        Self::push_event(out, group, channel, kind);
    }
}

// ---------------------------------------------------------------------------
// UMP encode (M2-104-UM v1.1.2)
// ---------------------------------------------------------------------------

/// Capacity of an [`UmpEncoder`]'s pending note-attribute table — the
/// transient `(group, channel, key) → attribute` state a
/// [`MidiKind::NoteAttribute`] waits in until its Note On/Off
/// arrives. Bounded like the note ledger's fixed table; overflow and
/// displacement are counted defined skips, never silent loss.
pub const UMP_PENDING_ATTRIBUTE_CAPACITY: usize = 128;

/// One pending note attribute awaiting its Note On/Off — the
/// `(group, channel, key)` target packed into `target`, the frame
/// offset it was encoded at, plus the raw attribute fields carried
/// verbatim into the note packet.
#[derive(Copy, Clone)]
struct PendingAttribute {
    /// `group:4 | channel:4 | key:7` packed — 15 bits used.
    target: u16,
    /// Frame offset the attribute event carried — the wire's
    /// attribute→note contract is same-timestamp, so only a note at
    /// this exact offset may consume the attribute.
    frame: u32,
    /// Raw attribute type octet (M2-104-UM Table 8).
    attribute_type: u8,
    /// Raw 16-bit attribute data.
    data: u16,
}

/// Packs `(group, channel, key)` into the pending-table key —
/// `group:4 | channel:4 | key:7` (15 bits; the newtype invariants
/// already bound every field, the masks are defensive only).
const fn pending_target(group: u8, channel: u8, key: u8) -> u16 {
    ((group as u16 & 0xF) << 11) | ((channel as u16 & 0xF) << 7) | (key as u16 & 0x7F)
}

/// MT `0x4` word0 — `[MT:4][group:4][opcode:4][channel:4][index:16]`
/// (M2-104-UM §7.4), the encode-side mirror of the decoder's field
/// extraction. Field masks keep a caller bug from bleeding bits into
/// neighbouring fields.
const fn mt4_w0(group: u8, channel: u8, opcode: u8, index16: u32) -> u32 {
    0x4000_0000
        | ((group as u32 & 0xF) << 24)
        | ((opcode as u32 & 0xF) << 20)
        | ((channel as u32 & 0xF) << 16)
        | (index16 & 0xFFFF)
}

/// index16 for note-keyed MT `0x4` messages — `[r:1][note:7]` at bits
/// 14..8 plus the opcode's low byte (attribute type, per-note
/// controller index, or management flags).
const fn note_index16(key: u8, low: u8) -> u32 {
    ((key as u32) << 8) | low as u32
}

/// The shared two-word MT `0x4` packet shape — `w0` header/index,
/// `w1` data — every channel-voice encode arm produces.
const fn packet(group: u8, channel: u8, opcode: u8, index16: u32, word1: u32) -> UmpEncode {
    UmpEncode::Packet {
        words: [mt4_w0(group, channel, opcode, index16), word1],
    }
}

/// The outcome of encoding one canonical [`MidiEvent`] — see
/// [`UmpEncoder::encode`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UmpEncode {
    /// One UMP packet — always MT `0x4` (MIDI 2.0 Channel Voice),
    /// exactly two 32-bit words in wire order.
    Packet {
        /// `w0` header/index word, `w1` data word.
        words: [u32; 2],
    },
    /// The event was absorbed as pending note-attribute state — it
    /// emits no packet of its own; it merges into the next Note
    /// On/Off packet for the same `(group, channel, key)`.
    PendingAttribute,
    /// Defined skip — no UMP representation exists for the event
    /// (plugin-ABI-only vocabulary such as [`MidiKind::NoteExpression`],
    /// a reserved registered per-note controller index, an
    /// unencodable future variant, or a full pending-attribute
    /// table). Counted in [`UmpEncoder::skipped`]; never silent.
    Skipped,
}

/// A canonical [`MidiEvent`] → UMP MT `0x4` encoder — the write-side
/// counterpart of [`UmpDecoder`] and the single authority for the
/// M2-104-UM §7.4 word layouts in the encode direction.
///
/// Every encodable [`MidiKind`] maps to its MT `0x4` opcode; the
/// encoder never emits MT `0x2`. MT `0x4` shared opcodes carry the
/// same channel-voice semantics at canonical width, and emitting a
/// single dialect makes the §7.4 group MT-mixing violation
/// impossible by construction rather than merely detected.
///
/// [`MidiKind::NoteAttribute`] has no packet of its own — the
/// attribute is an inline field of the Note On/Off message (Table
/// 8). The encoder holds it as pending state keyed by
/// `(group, channel, key)` *and* the frame offset it arrived at,
/// and merges it into the next note packet for that target at the
/// same offset, preserving the wire's same-timestamp
/// attribute→note causal order. An attribute met by a note at a
/// different offset, or still pending at stream end, is a counted
/// defined skip — never silently merged across time. Pending state
/// is transient: one encoder serves one stream segment (e.g. one
/// block), and [`Self::reset`] clears it on discontinuity.
///
/// **RT contract:** RT-suitable — fixed-capacity state
/// (`UMP_PENDING_ATTRIBUTE_CAPACITY` entries), `encode` is bounded
/// `O(UMP_PENDING_ATTRIBUTE_CAPACITY)` integer work, no allocation.
#[derive(Clone)]
pub struct UmpEncoder {
    pending: [Option<PendingAttribute>; UMP_PENDING_ATTRIBUTE_CAPACITY],
    /// Defined skips since construction or the last [`Self::reset`].
    skipped: u32,
}

impl Default for UmpEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl UmpEncoder {
    /// An encoder with no pending attributes and a zeroed skip count.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pending: [const { None }; UMP_PENDING_ATTRIBUTE_CAPACITY],
            skipped: 0,
        }
    }

    /// Clears pending attribute state and the skip counter — call on
    /// transport restart, stream re-open or block boundary so stale
    /// attributes cannot leak across a discontinuity.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn reset(&mut self) {
        self.pending = [const { None }; UMP_PENDING_ATTRIBUTE_CAPACITY];
        self.skipped = 0;
    }

    /// Defined skips since construction or the last [`Self::reset`] —
    /// unencodable kinds, reserved registered per-note controller
    /// indices, pending-table overflow and displaced attributes.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn skipped(&self) -> u32 {
        self.skipped
    }

    /// Attributes still awaiting their note — the caller counts the
    /// remainder as defined skips at stream end.
    ///
    /// **RT contract:** RT-suitable — bounded `O(capacity)` scan.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending.iter().flatten().count()
    }

    /// Whether a pending attribute waits for a note on
    /// `(group, channel, key)` *at `frame_offset`* — lets a caller
    /// route that note through [`Self::encode`] so the attribute is
    /// not stranded. An attribute pending at a different offset does
    /// not qualify: it can never meet its note and expires as a
    /// counted skip instead of being merged across time.
    ///
    /// **RT contract:** RT-suitable — bounded `O(capacity)` scan.
    #[must_use]
    pub fn has_pending_attribute(
        &self,
        group: MidiGroup,
        channel: MidiChannel,
        key: NoteKey,
        frame_offset: u32,
    ) -> bool {
        let target = pending_target(group.get(), channel.get(), key.get());
        self.pending
            .iter()
            .flatten()
            .any(|attr| attr.target == target && attr.frame == frame_offset)
    }

    /// Index of the pending attribute for `target`, if held.
    fn pending_slot(&self, target: u16) -> Option<usize> {
        self.pending
            .iter()
            .position(|slot| slot.is_some_and(|attr| attr.target == target))
    }

    /// Removes and returns the pending attribute for
    /// `(group, channel, key)`, if any.
    fn take_pending(&mut self, group: u8, channel: u8, key: u8) -> Option<PendingAttribute> {
        let index = self.pending_slot(pending_target(group, channel, key))?;
        self.pending[index].take()
    }

    /// Encodes one canonical event to its UMP MT `0x4` packet.
    ///
    /// `frame_offset` is the event's position within the block or
    /// stream segment the encoder serves — the same clock the
    /// attribute→note causal contract is stated in. Shared
    /// channel-voice kinds encode at canonical width — the 32-bit
    /// data fields carry verbatim, while the 16-bit
    /// velocity/attribute-data fields narrow via
    /// [`MidiValue::as_u16`] (the documented round-to-nearest
    /// narrowing — exact for every value that originated from a
    /// ≤ 16-bit source). [`MidiKind::NoteOn`] / [`MidiKind::NoteOff`]
    /// merge a pending attribute for their `(group, channel, key)`
    /// into the packet's attribute fields only when it was encoded
    /// at the *same* `frame_offset` — the wire's same-timestamp
    /// attribute→note order. A pending attribute met by a note at a
    /// different offset can never be its note: it expires as a
    /// counted defined skip and the note encodes without it.
    ///
    /// **RT contract:** RT-suitable — bounded
    /// `O(UMP_PENDING_ATTRIBUTE_CAPACITY)` table scan, no allocation.
    pub fn encode(&mut self, event: &MidiEvent, frame_offset: u32) -> UmpEncode {
        let group = event.group.get();
        let channel = event.channel.get();
        match event.kind {
            MidiKind::NoteOn { key, velocity } => {
                self.encode_note(group, channel, 0x9, key, velocity, frame_offset)
            }
            MidiKind::NoteOff { key, velocity } => {
                self.encode_note(group, channel, 0x8, key, velocity, frame_offset)
            }
            MidiKind::PerNoteControlChange {
                key,
                controller,
                value,
            } => self.encode_per_note_cc(group, channel, key, controller, value),
            // 0x2 Registered (RPN) / 0x3 Assignable (NRPN) Controller:
            // index16 = [r:1][bank:7][r:1][index:7] → 14-bit number.
            MidiKind::RegisteredController {
                space,
                number,
                value,
            } => {
                let opcode = match space {
                    MidiControllerSpace::Registered => 0x2,
                    MidiControllerSpace::Assignable => 0x3,
                };
                let number = u32::from(number.get());
                packet(
                    group,
                    channel,
                    opcode,
                    ((number >> 7) << 8) | (number & 0x7F),
                    value,
                )
            }
            // 0x6 Per-Note Pitch Bend: index16 = [r:1][note:7][r:8].
            MidiKind::PerNotePitchBend { key, value } => packet(
                group,
                channel,
                0x6,
                note_index16(key.get(), 0),
                MidiValue::bend_as_u32(value),
            ),
            // 0x8 Note Off / 0x9 Note On: index16 = [r:1][note:7]
            // [attribute_type:8]; word1 = [velocity:16]
            // [attribute_data:16] — see [`Self::encode_note`].
            // 0xA Poly Pressure / 0xD Channel Pressure: index16
            // reserved (note-keyed for 0xA, all-reserved for 0xD);
            // word1 carries the 32-bit pressure verbatim.
            MidiKind::PolyPressure { key, pressure } => {
                packet(group, channel, 0xA, note_index16(key.get(), 0), pressure)
            }
            // 0xB Control Change: index16 = [r:1][ctrl:7][r:8].
            MidiKind::ControlChange { controller, value } => {
                packet(group, channel, 0xB, u32::from(controller.get()) << 8, value)
            }
            // 0xC Program Change: index16 = [r:8][flags:7][B:1] —
            // `B` (Bank Valid) is the low bit; word1 =
            // [r:8][program:7][r:1][bank_msb:7][r:1][bank_lsb:7].
            MidiKind::ProgramChange { program } => {
                packet(group, channel, 0xC, 0, u32::from(program.get()) << 24)
            }
            MidiKind::BankedProgramChange {
                program,
                bank_msb,
                bank_lsb,
            } => packet(
                group,
                channel,
                0xC,
                0x0001,
                (u32::from(program.get()) << 24)
                    | (u32::from(bank_msb.get()) << 8)
                    | u32::from(bank_lsb.get()),
            ),
            MidiKind::ChannelPressure { pressure } => packet(group, channel, 0xD, 0, pressure),
            // 0xE Pitch Bend: index16 reserved; word1 is the 32-bit
            // unsigned-bipolar value (`0x8000_0000` center).
            MidiKind::PitchBend { value } => {
                packet(group, channel, 0xE, 0, MidiValue::bend_as_u32(value))
            }
            // 0xF Per-Note Management: index16 = [r:1][note:7]
            // [r:6][D:1][S:1]; word1 unused.
            MidiKind::PerNoteManagement { key, detach, reset } => {
                let flags = (u8::from(detach) << 1) | u8::from(reset);
                packet(group, channel, 0xF, note_index16(key.get(), flags), 0)
            }
            // The attribute is an inline field of the Note On/Off
            // message — it has no packet of its own and waits as
            // pending state for its note.
            MidiKind::NoteAttribute {
                key,
                attribute_type,
                data,
            } => self.store_pending(
                group,
                channel,
                key.get(),
                attribute_type,
                data,
                frame_offset,
            ),
            // Plugin-ABI-only vocabulary — no UMP form exists. The
            // match is exhaustive (same-crate convention as
            // `lower_event`): a future `MidiKind` variant fails to
            // compile here until it gets an explicit encode or a
            // counted skip.
            MidiKind::NoteExpression { .. } => {
                self.skipped += 1;
                UmpEncode::Skipped
            }
        }
    }

    /// Per-Note Controller encode — opcode `0x0` Registered /
    /// `0x1` Assignable; index16 = `[r:1][note:7][ctrl:8]`. A
    /// registered index outside Appendix A's allocation is a counted
    /// defined skip.
    fn encode_per_note_cc(
        &mut self,
        group: u8,
        channel: u8,
        key: NoteKey,
        controller: PerNoteController,
        value: u32,
    ) -> UmpEncode {
        if controller.space == MidiControllerSpace::Registered
            && !is_registered_per_note_controller(controller.index)
        {
            self.skipped += 1;
            return UmpEncode::Skipped;
        }
        let opcode = match controller.space {
            MidiControllerSpace::Registered => 0x0,
            MidiControllerSpace::Assignable => 0x1,
        };
        packet(
            group,
            channel,
            opcode,
            note_index16(key.get(), controller.index),
            value,
        )
    }

    /// Note On/Off encode (`opcode` `0x8`/`0x9`): merges the pending
    /// attribute for `(group, channel, key)` — the wire's
    /// attribute→note causal order — into the packet's attribute
    /// fields (`attribute_type 0x00`, `data 0` when none waits). The
    /// merge requires the attribute's stored `frame_offset` to equal
    /// this note's: an attribute waiting at another offset is
    /// expired — removed and counted as a defined skip — because the
    /// same-timestamp contract says it can never belong to this note.
    fn encode_note(
        &mut self,
        group: u8,
        channel: u8,
        opcode: u8,
        key: NoteKey,
        velocity: u32,
        frame_offset: u32,
    ) -> UmpEncode {
        let (attribute_type, data) = match self.take_pending(group, channel, key.get()) {
            Some(attr) if attr.frame == frame_offset => (attr.attribute_type, attr.data),
            Some(_) => {
                self.skipped += 1;
                (0, 0)
            }
            None => (0, 0),
        };
        let velocity16 = u32::from(MidiValue::as_u16(velocity));
        UmpEncode::Packet {
            words: [
                mt4_w0(
                    group,
                    channel,
                    opcode,
                    note_index16(key.get(), attribute_type),
                ),
                (velocity16 << 16) | u32::from(data),
            ],
        }
    }

    /// Stores a [`MidiKind::NoteAttribute`] as pending state for its
    /// `(group, channel, key)` target at `frame_offset`. A same-target
    /// attribute already waiting can never meet its note — its note
    /// would have consumed it first — so the displaced attribute is a
    /// counted defined loss and the latest wins. A full table rejects
    /// the incoming attribute as a counted defined skip.
    fn store_pending(
        &mut self,
        group: u8,
        channel: u8,
        key: u8,
        attribute_type: u8,
        data: u16,
        frame_offset: u32,
    ) -> UmpEncode {
        let attr = PendingAttribute {
            target: pending_target(group, channel, key),
            frame: frame_offset,
            attribute_type,
            data,
        };
        if let Some(index) = self.pending_slot(attr.target) {
            self.pending[index] = Some(attr);
            self.skipped += 1;
            return UmpEncode::PendingAttribute;
        }
        if let Some(slot) = self.pending.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(attr);
            return UmpEncode::PendingAttribute;
        }
        self.skipped += 1;
        UmpEncode::Skipped
    }
}

// ---------------------------------------------------------------------------
// Capability features
// ---------------------------------------------------------------------------

/// A protocol or per-note feature a device port or plugin adapter
/// declares support for — the shared vocabulary behind
/// `MidiPortCapabilities`-style declarations on both sides of the
/// boundary (design D8).
///
/// Features are *declared*, never negotiated implicitly: a consumer
/// that receives an event kind its declared features do not cover
/// applies its own defined-skip policy (count it, never silently
/// drop).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MidiFeature {
    /// MIDI 1.0 channel voice (status bytes `0x8n`–`0xEn`).
    Midi1ChannelVoice,
    /// UMP MT `0x2` — MIDI 1.0 channel voice carried in UMP packets.
    UmpMidi1ChannelVoice,
    /// UMP MT `0x4` — MIDI 2.0 channel voice.
    UmpMidi2ChannelVoice,
    /// UMP registered/assignable per-note controllers (opcodes
    /// `0x0`/`0x1`).
    UmpPerNoteControllers,
    /// UMP per-note pitch bend (opcode `0x6`).
    UmpPerNotePitchBend,
    /// UMP per-note management detach/reset (opcode `0xF`).
    UmpPerNoteManagement,
    /// UMP note attributes carried on Note On/Off.
    UmpNoteAttributes,
    /// UMP registered/assignable (RPN/NRPN) controllers (opcodes
    /// `0x2`/`0x3`).
    UmpRegisteredControllers,
    /// UMP JR Timestamp utility messages.
    UmpTimestamps,
    /// MIDI 1.0 system-exclusive.
    Midi1SysEx,
    /// MIDI 2.0 universal system-exclusive (8-byte chunks).
    Midi2SysEx8,
    /// MPE zone channel allocation — an RF mechanism layered on the
    /// wire protocols, not itself a wire feature.
    MpeZoneAllocation,
    /// Plugin-ABI note expressions (CLAP `NoteExpressionEvent`, VST3
    /// `kNoteExpressionValueEvent`) in neutral form.
    NoteExpression,
}

impl MidiFeature {
    /// Whether this feature is carried by UMP message types — i.e. it
    /// can appear in traffic [`UmpDecoder`] sees.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn is_ump(self) -> bool {
        matches!(
            self,
            Self::UmpMidi1ChannelVoice
                | Self::UmpMidi2ChannelVoice
                | Self::UmpPerNoteControllers
                | Self::UmpPerNotePitchBend
                | Self::UmpPerNoteManagement
                | Self::UmpNoteAttributes
                | Self::UmpRegisteredControllers
                | Self::UmpTimestamps
        )
    }

    /// Stable declaration-order index `0..=12` — the [`MidiFeatureSet`]
    /// bit position. Adding a variant requires updating this match;
    /// the compiler enforces it because the match is exhaustive.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn index(self) -> u32 {
        match self {
            Self::Midi1ChannelVoice => 0,
            Self::UmpMidi1ChannelVoice => 1,
            Self::UmpMidi2ChannelVoice => 2,
            Self::UmpPerNoteControllers => 3,
            Self::UmpPerNotePitchBend => 4,
            Self::UmpPerNoteManagement => 5,
            Self::UmpNoteAttributes => 6,
            Self::UmpRegisteredControllers => 7,
            Self::UmpTimestamps => 8,
            Self::Midi1SysEx => 9,
            Self::Midi2SysEx8 => 10,
            Self::MpeZoneAllocation => 11,
            Self::NoteExpression => 12,
        }
    }
}

/// Every declared [`MidiFeature`] in index order — the iteration
/// domain for [`MidiFeatureSet::iter`].
const MIDI_FEATURES: [MidiFeature; 13] = [
    MidiFeature::Midi1ChannelVoice,
    MidiFeature::UmpMidi1ChannelVoice,
    MidiFeature::UmpMidi2ChannelVoice,
    MidiFeature::UmpPerNoteControllers,
    MidiFeature::UmpPerNotePitchBend,
    MidiFeature::UmpPerNoteManagement,
    MidiFeature::UmpNoteAttributes,
    MidiFeature::UmpRegisteredControllers,
    MidiFeature::UmpTimestamps,
    MidiFeature::Midi1SysEx,
    MidiFeature::Midi2SysEx8,
    MidiFeature::MpeZoneAllocation,
    MidiFeature::NoteExpression,
];

/// A fixed-capacity set of [`MidiFeature`] values — a `u32` bitmask,
/// `Copy`, allocation-free. Feature indices are stable within a
/// release; the set is for in-process capability declaration, not
/// wire serialization.
///
/// **RT contract:** RT-suitable — `Copy` value type, `const` builders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MidiFeatureSet(u32);

impl MidiFeatureSet {
    /// The empty set.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn empty() -> Self {
        Self(0)
    }

    /// The set with `feature` added.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn with(self, feature: MidiFeature) -> Self {
        Self(self.0 | (1 << feature.index()))
    }

    /// Whether `feature` is present.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn contains(self, feature: MidiFeature) -> bool {
        self.0 & (1 << feature.index()) != 0
    }

    /// The raw bitmask — diagnostic/introspection only.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Present features in declaration order.
    ///
    /// **RT contract:** non-RT — returns an iterator (no allocation).
    pub fn iter(self) -> impl Iterator<Item = MidiFeature> {
        MIDI_FEATURES
            .iter()
            .copied()
            .filter(move |f| self.contains(*f))
    }
}

// ---------------------------------------------------------------------------
// MPE zone allocation
// ---------------------------------------------------------------------------

/// An MPE zone identifier — supplier-assigned, `0..=255`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MpeZoneId(pub u8);

/// A bounded set of MIDI channels as a 16-bit mask — bit `i` is channel
/// `i`. Allocation order is always ascending channel number, keeping
/// behavior deterministic.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelSet(u16);

impl ChannelSet {
    /// The empty set.
    pub const EMPTY: Self = Self(0);

    /// The empty set.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new() -> Self {
        Self::EMPTY
    }

    /// Wraps raw mask bits (`bit i` = channel `i`).
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// The raw mask bits.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Whether the set has no members.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Number of member channels (`0..=16`).
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn len(self) -> u32 {
        self.0.count_ones()
    }

    /// Whether `channel` is a member.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn contains(self, channel: MidiChannel) -> bool {
        self.0 & (1u16 << channel.get()) != 0
    }

    /// Adds `channel`; returns `true` when it was not already present.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn insert(&mut self, channel: MidiChannel) -> bool {
        let bit = 1u16 << channel.get();
        let had = self.0 & bit != 0;
        self.0 |= bit;
        !had
    }

    /// Removes `channel`; returns `true` when it was present.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn remove(&mut self, channel: MidiChannel) -> bool {
        let bit = 1u16 << channel.get();
        let had = self.0 & bit != 0;
        self.0 &= !bit;
        had
    }

    /// Member channels in ascending order — the deterministic order
    /// [`MpeAllocator`] assigns channels.
    ///
    /// **RT contract:** RT-suitable — bounded iterator, no allocation.
    #[must_use]
    pub fn iter(self) -> ChannelSetIter {
        ChannelSetIter { bits: self.0 }
    }
}

/// Iterator over a [`ChannelSet`]'s members in ascending channel
/// order.
///
/// **RT contract:** RT-suitable — `Copy`-sized, no allocation.
#[derive(Copy, Clone, Debug)]
pub struct ChannelSetIter {
    bits: u16,
}

// `copy_iterator`: the iterator is intentionally `Copy` so callers can
// snapshot iteration state cheaply; `IntoIterator` would add nothing.
#[allow(clippy::copy_iterator)]
impl Iterator for ChannelSetIter {
    type Item = MidiChannel;

    fn next(&mut self) -> Option<Self::Item> {
        if self.bits == 0 {
            return None;
        }
        let index = self.bits.trailing_zeros();
        self.bits &= self.bits - 1;
        // `index` is a set-bit position of a u16 → `0..=15`, always a
        // valid channel.
        u8::try_from(index)
            .ok()
            .and_then(|v| MidiChannel::new(v).ok())
    }
}

/// The reason an [`MpeZone`] failed validation.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MpeZoneError {
    /// `member_channels` was empty — a zone needs at least one member.
    EmptyMemberChannels,
    /// The master channel was also listed as a member channel.
    MasterIsMemberChannel,
}

impl core::fmt::Display for MpeZoneError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EmptyMemberChannels => {
                write!(f, "mpe zone has no member channels")
            }
            Self::MasterIsMemberChannel => {
                write!(f, "mpe master channel cannot be a member channel")
            }
        }
    }
}

impl core::error::Error for MpeZoneError {}

/// An MPE zone: one master channel plus the member channels notes are
/// allocated across. The master channel carries zone-wide controllers
/// (pitch bend, modulation); member channels carry per-note voice.
///
/// Construction validates the two invariants a zone must hold; the
/// fields stay public for inspection, so [`Self::validate`] re-checks
/// after mutation.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MpeZone {
    /// Supplier-assigned zone id.
    pub zone_id: MpeZoneId,
    /// The zone's master channel.
    pub master_channel: MidiChannel,
    /// Channels notes are allocated across (never includes the master).
    pub member_channels: ChannelSet,
}

impl MpeZone {
    /// Creates a zone, validating `member_channels` is non-empty and
    /// excludes `master_channel`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn new(
        zone_id: MpeZoneId,
        master_channel: MidiChannel,
        member_channels: ChannelSet,
    ) -> Result<Self, MpeZoneError> {
        if member_channels.is_empty() {
            return Err(MpeZoneError::EmptyMemberChannels);
        }
        if member_channels.contains(master_channel) {
            return Err(MpeZoneError::MasterIsMemberChannel);
        }
        Ok(Self {
            zone_id,
            master_channel,
            member_channels,
        })
    }

    /// Re-validates the invariants after field mutation.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    pub const fn validate(&self) -> Result<(), MpeZoneError> {
        if self.member_channels.is_empty() {
            return Err(MpeZoneError::EmptyMemberChannels);
        }
        if self.member_channels.contains(self.master_channel) {
            return Err(MpeZoneError::MasterIsMemberChannel);
        }
        Ok(())
    }
}

/// One note → member-channel binding inside a zone.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MpeAllocation {
    /// The zone the channel belongs to.
    pub zone_id: MpeZoneId,
    /// The member channel the note is bound to.
    pub member_channel: MidiChannel,
    /// The bound note.
    pub note: NoteKey,
}

/// What [`MpeAllocator`] does when every member channel is bound —
/// declared by the consumer, never implicit (design D6).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MpeExhaustionPolicy {
    /// The allocation fails with [`MpeAllocError::Exhausted`]; the
    /// consumer decides what happens to the note (reject, its own
    /// steal policy, or drop). RF never steals implicitly.
    RejectNew,
    /// The least-recently allocated binding is displaced and its
    /// channel reused; [`MpeAllocOutcome::displaced`] reports the
    /// stolen binding so the consumer can emit the required Note Offs
    /// before the new note sounds on that channel.
    StealOldest,
}

/// Why [`MpeAllocator::allocate`] failed.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MpeAllocError {
    /// Every member channel is bound and the policy is
    /// [`MpeExhaustionPolicy::RejectNew`].
    Exhausted,
}

impl core::fmt::Display for MpeAllocError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Exhausted => write!(f, "mpe zone member channels exhausted"),
        }
    }
}

impl core::error::Error for MpeAllocError {}

/// The result of a successful [`MpeAllocator::allocate`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MpeAllocOutcome {
    /// The binding now in effect for the requested note.
    pub allocation: MpeAllocation,
    /// The binding displaced by this allocation under
    /// [`MpeExhaustionPolicy::StealOldest`]; `None` for a fresh
    /// allocation or an idempotent re-allocation.
    pub displaced: Option<MpeAllocation>,
}

/// A private slot in [`MpeAllocator`]: the binding plus a monotonically
/// increasing sequence number used by `StealOldest`.
#[derive(Copy, Clone, Debug)]
struct MpeSlot {
    channel: MidiChannel,
    note: NoteKey,
    order: u32,
}

/// Fixed-capacity MPE channel allocator for one zone — the mechanism
/// half of MPE support (design D6). It owns only the note → channel
/// bindings; when to allocate, release, declare zones and what to do
/// on [`MpeAllocError::Exhausted`] is consumer policy.
///
/// Allocation is deterministic: member channels are scanned in
/// ascending order and `StealOldest` displaces the binding with the
/// smallest allocation sequence number. Re-allocating an
/// already-bound note is idempotent and reports the existing binding.
///
/// **RT contract:** RT-suitable — fixed 16-slot state, `Copy`-sized
/// operations, no allocation, no blocking.
#[derive(Clone)]
pub struct MpeAllocator {
    zone: MpeZone,
    policy: MpeExhaustionPolicy,
    slots: [Option<MpeSlot>; 16],
    next_order: u32,
}

impl MpeAllocator {
    /// Creates an allocator for `zone` under `policy`.
    ///
    /// **RT contract:** RT-suitable — `const`-equivalent, no allocation.
    pub fn new(zone: MpeZone, policy: MpeExhaustionPolicy) -> Result<Self, MpeZoneError> {
        zone.validate()?;
        Ok(Self {
            zone,
            policy,
            slots: [None; 16],
            next_order: 0,
        })
    }

    /// The zone this allocator serves.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn zone(&self) -> MpeZone {
        self.zone
    }

    /// The declared exhaustion policy.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn policy(&self) -> MpeExhaustionPolicy {
        self.policy
    }

    /// Number of live bindings (`0..=16`).
    ///
    /// **RT contract:** RT-suitable — bounded scan, no allocation.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// The full binding for `note`, if any.
    ///
    /// **RT contract:** RT-suitable — bounded scan, no allocation.
    #[must_use]
    pub fn allocation_of(&self, note: NoteKey) -> Option<MpeAllocation> {
        self.slots
            .iter()
            .flatten()
            .find(|s| s.note == note)
            .map(|s| MpeAllocation {
                zone_id: self.zone.zone_id,
                member_channel: s.channel,
                note,
            })
    }

    /// The member channel `note` is bound to, if any.
    ///
    /// **RT contract:** RT-suitable — bounded scan, no allocation.
    #[must_use]
    pub fn channel_of(&self, note: NoteKey) -> Option<MidiChannel> {
        self.allocation_of(note).map(|a| a.member_channel)
    }

    /// Binds `note` to a member channel.
    ///
    /// - Already bound → idempotent: returns the existing binding with
    ///   `displaced: None`.
    /// - Free member channel → lowest channel number wins.
    /// - Exhausted → [`MpeExhaustionPolicy`] decides: `RejectNew`
    ///   returns [`MpeAllocError::Exhausted`]; `StealOldest` displaces
    ///   the least-recently allocated binding and reports it in
    ///   `displaced` so the consumer can Note Off the stolen note on
    ///   that channel before reuse.
    ///
    /// **RT contract:** RT-suitable — bounded `O(16)` work, no
    /// allocation, no blocking.
    pub fn allocate(&mut self, note: NoteKey) -> Result<MpeAllocOutcome, MpeAllocError> {
        if let Some(existing) = self.allocation_of(note) {
            return Ok(MpeAllocOutcome {
                allocation: existing,
                displaced: None,
            });
        }
        for channel in self.zone.member_channels.iter() {
            let slot = &mut self.slots[usize::from(channel.get())];
            if slot.is_none() {
                let order = self.next_order;
                self.next_order = self.next_order.wrapping_add(1);
                *slot = Some(MpeSlot {
                    channel,
                    note,
                    order,
                });
                return Ok(MpeAllocOutcome {
                    allocation: MpeAllocation {
                        zone_id: self.zone.zone_id,
                        member_channel: channel,
                        note,
                    },
                    displaced: None,
                });
            }
        }
        match self.policy {
            MpeExhaustionPolicy::RejectNew => Err(MpeAllocError::Exhausted),
            MpeExhaustionPolicy::StealOldest => {
                // Exhaustion means every member channel is bound, so a
                // victim slot exists; the fallback keeps the function
                // total if the zone was mutated into an inconsistent
                // state.
                let mut victim: Option<(usize, MpeSlot)> = None;
                for (index, slot) in self.slots.iter().enumerate() {
                    if let Some(s) = slot
                        && victim.is_none_or(|(_, v)| s.order < v.order)
                    {
                        victim = Some((index, *s));
                    }
                }
                let Some((index, taken)) = victim else {
                    return Err(MpeAllocError::Exhausted);
                };
                let order = self.next_order;
                self.next_order = self.next_order.wrapping_add(1);
                self.slots[index] = Some(MpeSlot {
                    channel: taken.channel,
                    note,
                    order,
                });
                Ok(MpeAllocOutcome {
                    allocation: MpeAllocation {
                        zone_id: self.zone.zone_id,
                        member_channel: taken.channel,
                        note,
                    },
                    displaced: Some(MpeAllocation {
                        zone_id: self.zone.zone_id,
                        member_channel: taken.channel,
                        note: taken.note,
                    }),
                })
            }
        }
    }

    /// Releases the binding for `note`; returns `true` when one
    /// existed.
    ///
    /// **RT contract:** RT-suitable — bounded scan, no allocation.
    pub fn release(&mut self, note: NoteKey) -> bool {
        for slot in &mut self.slots {
            if slot.is_some_and(|s| s.note == note) {
                *slot = None;
                return true;
            }
        }
        false
    }

    /// Releases whatever note is bound to `channel`; returns the
    /// displaced allocation, if any.
    ///
    /// **RT contract:** RT-suitable — `O(1)`, no allocation.
    pub fn release_channel(&mut self, channel: MidiChannel) -> Option<MpeAllocation> {
        let zone_id = self.zone.zone_id;
        self.slots
            .get_mut(usize::from(channel.get()))
            .and_then(Option::take)
            .map(|s| MpeAllocation {
                zone_id,
                member_channel: channel,
                note: s.note,
            })
    }

    /// Releases every binding; returns the number released. Used on
    /// transport stop / panic cleanup so no channel stays bound across
    /// a discontinuity.
    ///
    /// **RT contract:** RT-suitable — bounded `O(16)`, no allocation.
    pub fn release_all(&mut self) -> usize {
        let mut released = 0usize;
        for slot in &mut self.slots {
            if slot.take().is_some() {
                released += 1;
            }
        }
        released
    }
}

// ---------------------------------------------------------------------------
// Explicit MIDI 1.0 conversion
// ---------------------------------------------------------------------------

/// How faithfully [`transcode_to_midi1`] preserved its input — the
/// worst loss class observed across all input events, graded
/// `Exact` < `Narrowed` < `Lossy` < `Unsupported`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MidiFidelity {
    /// Every input event converted with no information change.
    Exact,
    /// Converted with precision narrowing (value requantization).
    Narrowed,
    /// Converted with semantic loss — dropped attributes, per-note →
    /// channel remapping, or defined in-conversion skips.
    Lossy,
    /// At least one input event had no MIDI 1.0 representation and
    /// was dropped.
    Unsupported,
}

/// The field whose precision was narrowed — the payload of
/// [`MidiConversionLoss::PrecisionNarrowed`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MidiField {
    /// 32-bit controller data → 7-bit MIDI 1.0 CC value.
    ControllerValue,
    /// 16/32-bit velocity or pressure → 7-bit.
    VelocityPressure,
    /// 32-bit pitch bend → 14-bit.
    PitchBendValue,
    /// 16-bit note-attribute data.
    AttributeData,
    /// Bank-select values.
    BankSelect,
}

/// One recorded conversion loss — why an input event was dropped,
/// narrowed or remapped. Bounded samples live in
/// [`MidiConversionReport::loss_samples`]; [`MidiConversionReport::
/// losses_total`] counts every recorded loss including those beyond
/// sample capacity.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MidiConversionLoss {
    /// A value field was requantized to a narrower wire range.
    PrecisionNarrowed {
        /// Which field narrowed.
        field: MidiField,
    },
    /// Per-note identity could not be preserved and the event was
    /// dropped rather than silently retargeted.
    NoteIdentityDropped,
    /// A note attribute has no MIDI 1.0 representation and was
    /// dropped.
    AttributeDropped,
    /// A per-note message was handled against MPE allocation state.
    /// `Some(zone)` = lowered to the channel-scoped analog on that
    /// zone's member channel; `None` = no allocation existed, so the
    /// event was dropped (graded `Unsupported`).
    PerNoteToChannel {
        /// The zone whose allocation applied, `None` when unallocated.
        allocation: Option<MpeZoneId>,
    },
    /// The event kind has no MIDI 1.0 representation. `opcode` is the
    /// UMP MT `0x4` opcode for wire-sourced events; `0xFF` marks
    /// non-wire (plugin-ABI-derived) sources such as note expressions.
    UnsupportedMessage {
        /// UMP opcode, or `0xFF` for non-wire sources.
        opcode: u8,
    },
}

/// Number of loss samples [`MidiConversionReport`] retains — the
/// first N losses are kept verbatim; `losses_total` always counts all.
pub const MIDI_CONVERSION_LOSS_CAPACITY: usize = 16;

/// The outcome of one [`transcode_to_midi1`] call: counts, worst
/// fidelity, bounded loss samples and defined truncation.
///
/// **RT contract:** RT-suitable — fixed-size value type, no
/// allocation.
#[derive(Clone)]
pub struct MidiConversionReport {
    /// Input events examined.
    pub input_count: u32,
    /// Events written to `out`.
    pub output_count: u32,
    /// Worst fidelity observed across inputs.
    pub fidelity: MidiFidelity,
    /// First [`MIDI_CONVERSION_LOSS_CAPACITY`] losses, in order;
    /// `None`-filled tail beyond the recorded count.
    pub loss_samples: [Option<MidiConversionLoss>; MIDI_CONVERSION_LOSS_CAPACITY],
    /// Total losses recorded (may exceed sample capacity).
    pub losses_total: u64,
    /// Inputs not converted because `out` filled — defined truncation,
    /// counted not silent.
    pub unprocessed: u32,
}

impl Default for MidiConversionReport {
    fn default() -> Self {
        Self {
            input_count: 0,
            output_count: 0,
            fidelity: MidiFidelity::Exact,
            loss_samples: [None; MIDI_CONVERSION_LOSS_CAPACITY],
            losses_total: 0,
            unprocessed: 0,
        }
    }
}

impl MidiConversionReport {
    /// Iterates the retained loss samples in order.
    ///
    /// **RT contract:** RT-suitable — bounded iterator, no allocation.
    pub fn losses(&self) -> impl Iterator<Item = MidiConversionLoss> + '_ {
        self.loss_samples.iter().flatten().copied()
    }

    fn record_loss(&mut self, loss: MidiConversionLoss) {
        self.losses_total += 1;
        if let Some(slot) = self.loss_samples.iter_mut().find(|s| s.is_none()) {
            *slot = Some(loss);
        }
    }
}

/// What one input event produced during [`transcode_to_midi1`].
enum LowerOutcome {
    /// `count` events written into the provided `out` slice; up to
    /// two losses accompany drops, remaps and value narrowing — one
    /// semantic loss plus one [`MidiConversionLoss::PrecisionNarrowed`]
    /// on an emitted value.
    Written {
        /// Events emitted (0 for a dropped input).
        count: usize,
        /// This event's fidelity grade.
        fidelity: MidiFidelity,
        /// Losses recorded for this event, in record order.
        losses: [Option<MidiConversionLoss>; 2],
    },
    /// The event's expansion did not fit `out` — defined truncation.
    NoRoom,
}

/// Quantizes a canonical `u32` into MIDI 1.0 7-bit range when it is
/// not already representable — round-to-nearest via [`MidiValue`],
/// the same narrowing the MIDI 1.0 wire adapters apply. Returns the
/// emitted canonical value and `Some(field)` when narrowing occurred;
/// `(value, None)` when the value already fits.
fn narrow_to_midi1_u7(value: u32, field: MidiField) -> (u32, Option<MidiField>) {
    let narrowed = MidiValue::from_u7(MidiValue::as_u7(value));
    if narrowed == value {
        (value, None)
    } else {
        (narrowed, Some(field))
    }
}

/// [`narrow_to_midi1_u7`] for canonical `i32` pitch bend → the MIDI
/// 1.0 14-bit range, round-to-nearest via [`MidiValue`].
fn narrow_to_midi1_bend(value: i32, field: MidiField) -> (i32, Option<MidiField>) {
    let narrowed = MidiValue::bend_from_u14(MidiValue::bend_as_u14(value));
    if narrowed == value {
        (value, None)
    } else {
        (narrowed, Some(field))
    }
}

/// Fidelity grade for a passthrough lowering: `Narrowed` when a
/// value field required requantization, else `Exact`.
const fn passthrough_fidelity(narrowed: Option<MidiField>) -> MidiFidelity {
    if narrowed.is_some() {
        MidiFidelity::Narrowed
    } else {
        MidiFidelity::Exact
    }
}

/// Lowers one canonical event into `out` (MIDI 1.0-compatible
/// vocabulary). `mpe` is queried read-only — allocation is consumer
/// policy and happens before conversion, never inside it.
// One match arm per MidiKind variant — the lowering table is the
// contract, kept flat for auditability.
#[allow(clippy::too_many_lines)]
fn lower_event(
    event: &MidiEvent,
    mpe: Option<&MpeAllocator>,
    out: &mut [MidiEvent],
) -> LowerOutcome {
    // Single-event lowerings share this shape; `channel` is the
    // routing channel to write (source channel for passthrough, MPE
    // member channel for per-note lowering). `narrowed` records a
    // [`MidiConversionLoss::PrecisionNarrowed`] on top of `loss`.
    let single = |kind: MidiKind,
                  channel: MidiChannel,
                  fidelity: MidiFidelity,
                  loss: Option<MidiConversionLoss>,
                  narrowed: Option<MidiField>,
                  out: &mut [MidiEvent]|
     -> LowerOutcome {
        if out.is_empty() {
            return LowerOutcome::NoRoom;
        }
        out[0] = MidiEvent {
            group: event.group,
            channel,
            kind,
        };
        LowerOutcome::Written {
            count: 1,
            fidelity,
            losses: [
                loss,
                narrowed.map(|field| MidiConversionLoss::PrecisionNarrowed { field }),
            ],
        }
    };
    let dropped = |fidelity: MidiFidelity, loss: MidiConversionLoss| LowerOutcome::Written {
        count: 0,
        fidelity,
        losses: [Some(loss), None],
    };
    match event.kind {
        // Native MIDI 1.0 channel voice — passthrough. Values wider
        // than the MIDI 1.0 wire (16/32-bit UMP-sourced velocity,
        // pressure and CC data; 32-bit pitch bend) quantize
        // round-to-nearest into range and record
        // `PrecisionNarrowed`; in-range values stay `Exact`. No value
        // ever passes through silently.
        MidiKind::NoteOn { key, velocity } => {
            let (velocity, narrowed) = narrow_to_midi1_u7(velocity, MidiField::VelocityPressure);
            single(
                MidiKind::NoteOn { key, velocity },
                event.channel,
                passthrough_fidelity(narrowed),
                None,
                narrowed,
                out,
            )
        }
        MidiKind::NoteOff { key, velocity } => {
            let (velocity, narrowed) = narrow_to_midi1_u7(velocity, MidiField::VelocityPressure);
            single(
                MidiKind::NoteOff { key, velocity },
                event.channel,
                passthrough_fidelity(narrowed),
                None,
                narrowed,
                out,
            )
        }
        MidiKind::ControlChange { controller, value } => {
            let (value, narrowed) = narrow_to_midi1_u7(value, MidiField::ControllerValue);
            single(
                MidiKind::ControlChange { controller, value },
                event.channel,
                passthrough_fidelity(narrowed),
                None,
                narrowed,
                out,
            )
        }
        MidiKind::PitchBend { value } => {
            let (value, narrowed) = narrow_to_midi1_bend(value, MidiField::PitchBendValue);
            single(
                MidiKind::PitchBend { value },
                event.channel,
                passthrough_fidelity(narrowed),
                None,
                narrowed,
                out,
            )
        }
        MidiKind::PolyPressure { key, pressure } => {
            let (pressure, narrowed) = narrow_to_midi1_u7(pressure, MidiField::VelocityPressure);
            single(
                MidiKind::PolyPressure { key, pressure },
                event.channel,
                passthrough_fidelity(narrowed),
                None,
                narrowed,
                out,
            )
        }
        MidiKind::ChannelPressure { pressure } => {
            let (pressure, narrowed) = narrow_to_midi1_u7(pressure, MidiField::VelocityPressure);
            single(
                MidiKind::ChannelPressure { pressure },
                event.channel,
                passthrough_fidelity(narrowed),
                None,
                narrowed,
                out,
            )
        }
        // Program number is 7-bit by construction — always exact.
        MidiKind::ProgramChange { .. } => single(
            event.kind,
            event.channel,
            MidiFidelity::Exact,
            None,
            None,
            out,
        ),
        // Banked program change → CC0 + CC32 + ProgramChange, the
        // MIDI 1.0 bank-select idiom. Exact at canonical scale.
        MidiKind::BankedProgramChange {
            program,
            bank_msb,
            bank_lsb,
        } => {
            if out.len() < 3 {
                return LowerOutcome::NoRoom;
            }
            let base = MidiEvent {
                group: event.group,
                channel: event.channel,
                kind: MidiKind::ProgramChange { program },
            };
            out[0] = MidiEvent {
                kind: MidiKind::ControlChange {
                    controller: MidiController::BANK_MSB,
                    value: MidiValue::from_u7(bank_msb.get()),
                },
                ..base
            };
            out[1] = MidiEvent {
                kind: MidiKind::ControlChange {
                    controller: MidiController::BANK_LSB,
                    value: MidiValue::from_u7(bank_lsb.get()),
                },
                ..base
            };
            out[2] = base;
            LowerOutcome::Written {
                count: 3,
                fidelity: MidiFidelity::Exact,
                losses: [None, None],
            }
        }
        // Per-note messages lower to their channel-scoped analog only
        // through a declared MPE allocation; otherwise they drop with
        // a recorded loss — never silently retargeted.
        MidiKind::PerNoteControlChange {
            key,
            controller,
            value,
        } => {
            let Some(allocation) = mpe.and_then(|a| a.allocation_of(key)) else {
                return dropped(
                    MidiFidelity::Unsupported,
                    MidiConversionLoss::PerNoteToChannel { allocation: None },
                );
            };
            // Only registered per-note controllers with a CC analog
            // lower; assignable space and spec-defined-but-unmapped
            // indices (incl. Pitch 7.25 fixed-point) are unsupported.
            let mappable = controller.space == MidiControllerSpace::Registered
                && is_cc_mappable_per_note_controller(controller.index);
            if !mappable {
                return dropped(
                    MidiFidelity::Unsupported,
                    MidiConversionLoss::UnsupportedMessage { opcode: 0x0 },
                );
            }
            let Ok(controller) = MidiController::new(controller.index) else {
                return dropped(
                    MidiFidelity::Unsupported,
                    MidiConversionLoss::UnsupportedMessage { opcode: 0x0 },
                );
            };
            // The 32-bit per-note value quantizes into the 7-bit CC
            // range — recorded alongside the remap loss.
            let (value, narrowed) = narrow_to_midi1_u7(value, MidiField::ControllerValue);
            single(
                MidiKind::ControlChange { controller, value },
                allocation.member_channel,
                MidiFidelity::Lossy,
                Some(MidiConversionLoss::PerNoteToChannel {
                    allocation: Some(allocation.zone_id),
                }),
                narrowed,
                out,
            )
        }
        MidiKind::PerNotePitchBend { key, value } => {
            let Some(allocation) = mpe.and_then(|a| a.allocation_of(key)) else {
                return dropped(
                    MidiFidelity::Unsupported,
                    MidiConversionLoss::PerNoteToChannel { allocation: None },
                );
            };
            // The 32-bit per-note bend quantizes into the 14-bit
            // channel-bend range — recorded alongside the remap loss.
            let (value, narrowed) = narrow_to_midi1_bend(value, MidiField::PitchBendValue);
            single(
                MidiKind::PitchBend { value },
                allocation.member_channel,
                MidiFidelity::Lossy,
                Some(MidiConversionLoss::PerNoteToChannel {
                    allocation: Some(allocation.zone_id),
                }),
                narrowed,
                out,
            )
        }
        // MIDI 2.0-only vocabulary with no MIDI 1.0 analog.
        MidiKind::PerNoteManagement { .. } => dropped(
            MidiFidelity::Unsupported,
            MidiConversionLoss::UnsupportedMessage { opcode: 0xF },
        ),
        MidiKind::NoteAttribute { .. } => {
            dropped(MidiFidelity::Lossy, MidiConversionLoss::AttributeDropped)
        }
        MidiKind::RegisteredController { space, .. } => dropped(
            MidiFidelity::Unsupported,
            MidiConversionLoss::UnsupportedMessage {
                opcode: if space == MidiControllerSpace::Registered {
                    0x2
                } else {
                    0x3
                },
            },
        ),
        // Non-wire (plugin-ABI-derived) source — `0xFF` marks it.
        MidiKind::NoteExpression { .. } => dropped(
            MidiFidelity::Unsupported,
            MidiConversionLoss::UnsupportedMessage { opcode: 0xFF },
        ),
    }
}

/// Converts canonical [`MidiEvent`]s into a MIDI 1.0-compatible
/// sequence — the explicit, opt-in conversion boundary (design D5).
///
/// Rules:
///
/// - Native MIDI 1.0 channel voice and `BankedProgramChange` (→
///   CC0 + CC32 + `ProgramChange`) convert exactly **when their
///   values fit the MIDI 1.0 wire width**. Wider UMP-sourced values
///   (16/32-bit velocity, pressure and CC data; 32-bit pitch bend)
///   quantize round-to-nearest into range via [`MidiValue`] — graded
///   [`MidiFidelity::Narrowed`] with a
///   [`MidiConversionLoss::PrecisionNarrowed`] record. No out-of-range
///   value ever passes through as `Exact`.
/// - Per-note messages lower to their channel-scoped analog **only**
///   through a declared [`MpeAllocator`] binding — recorded as
///   [`MidiConversionLoss::PerNoteToChannel`], graded `Lossy`, with
///   the same quantization rule applied to the lowered value (a
///   second [`MidiConversionLoss::PrecisionNarrowed`] when it does
///   not fit). Unallocated per-note messages drop with the same loss
///   kind and `allocation: None`, graded `Unsupported`. Nothing is
///   ever silently retargeted or stolen.
/// - MIDI 2.0-only vocabulary (per-note management, note attributes,
///   RPN/NRPN, note expressions) drops with a recorded loss.
/// - `out` filling is defined truncation: remaining inputs count into
///   `unprocessed`, never partially written.
///
/// This function never runs implicitly on the delivery path; callers
/// invoke it only when a consumer declares MIDI 1.0-only capability.
///
/// **RT contract:** RT-suitable — `O(input × 16)` bounded work, writes
/// only into `out`, no allocation, no blocking.
pub fn transcode_to_midi1(
    input: &[MidiEvent],
    mpe: Option<&MpeAllocator>,
    out: &mut [MidiEvent],
) -> MidiConversionReport {
    let mut report = MidiConversionReport {
        input_count: u32::try_from(input.len()).unwrap_or(u32::MAX),
        ..MidiConversionReport::default()
    };
    let mut written = 0usize;
    for (index, event) in input.iter().enumerate() {
        let remaining = &mut out[written..];
        match lower_event(event, mpe, remaining) {
            LowerOutcome::Written {
                count,
                fidelity,
                losses,
            } => {
                written += count;
                if fidelity > report.fidelity {
                    report.fidelity = fidelity;
                }
                for loss in losses.into_iter().flatten() {
                    report.record_loss(loss);
                }
            }
            LowerOutcome::NoRoom => {
                report.unprocessed = u32::try_from(input.len() - index).unwrap_or(u32::MAX);
                break;
            }
        }
    }
    report.output_count = u32::try_from(written).unwrap_or(u32::MAX);
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::{NoteExpressionKind, NoteExpressionValue};

    fn channel(v: u8) -> MidiChannel {
        MidiChannel::new(v).unwrap()
    }

    fn key(v: u8) -> NoteKey {
        NoteKey::new(v).unwrap()
    }

    fn group(v: u8) -> MidiGroup {
        MidiGroup::new(v).unwrap()
    }

    /// MT `0x2` word: `[MT:4][group:4][opcode:4][channel:4][r:1][d1:7][r:1][d2:7]`.
    fn midi1_word(mt_group_opcode_channel: u32, d1: u8, d2: u8) -> u32 {
        mt_group_opcode_channel | ((u32::from(d1) & 0x7F) << 8) | (u32::from(d2) & 0x7F)
    }

    /// MT `0x4` word0: `[MT:4][group:4][opcode:4][channel:4][index:16]`.
    fn midi2_w0(group: u8, opcode: u8, channel: u8, index16: u16) -> u32 {
        0x4000_0000
            | ((u32::from(group) & 0xF) << 24)
            | ((u32::from(opcode) & 0xF) << 20)
            | ((u32::from(channel) & 0xF) << 16)
            | u32::from(index16)
    }

    #[test]
    fn decodes_midi1_note_on_in_ump() {
        let mut dec = UmpDecoder::new();
        // group 0, opcode 0x9, channel 3, note 60, velocity 64.
        let w = midi1_word((0x2 << 28) | (0x9 << 20) | (3 << 16), 60, 64);
        let out = dec.decode_packet(&[w]);
        assert_eq!(out.event_count, 1);
        assert_eq!(out.skipped, 0);
        let ev = out.events()[0];
        assert_eq!(ev.group, group(0));
        assert_eq!(ev.channel, channel(3));
        assert!(matches!(
            ev.kind,
            MidiKind::NoteOn { key: k, velocity } if k == key(60) && velocity == MidiValue::from_u7(64)
        ));
        assert_eq!(dec.group_dialect(0), GroupDialectKind::Midi1ChannelVoice);
    }

    #[test]
    fn decodes_midi1_pitch_bend_and_program_change() {
        let mut dec = UmpDecoder::new();
        // Pitch bend opcode 0xE ch 0: lsb=0, msb=0x40 → raw 0x2000 = center.
        let bend = midi1_word((0x2 << 28) | (0xE << 20), 0, 0x40);
        // Program change opcode 0xC ch 1: program 5.
        let pc = midi1_word((0x2 << 28) | (0x1 << 24) | (0xC << 20) | (1 << 16), 5, 0);
        let out = dec.decode_packet(&[bend, pc]);
        assert_eq!(out.event_count, 2);
        assert_eq!(out.skipped, 0);
        assert!(matches!(
            out.events()[0].kind,
            MidiKind::PitchBend { value: 0 }
        ));
        assert!(matches!(
            out.events()[1].kind,
            MidiKind::ProgramChange { program } if program.get() == 5
        ));
        assert_eq!(out.events()[1].channel, channel(1));
        assert_eq!(out.events()[1].group, group(1));
    }

    #[test]
    fn decodes_midi2_note_on_with_attribute_before_note() {
        let mut dec = UmpDecoder::new();
        // group 1, opcode 0x9, channel 2, note 60, attribute_type 0x03.
        // word1 = [velocity:16][attribute_data:16] → velocity 0x5678,
        // attribute_data 0x1234.
        let w0 = midi2_w0(1, 0x9, 2, (60 << 8) | 0x03);
        let w1 = (0x5678u32 << 16) | 0x1234;
        let out = dec.decode_packet(&[w0, w1]);
        assert_eq!(out.event_count, 2);
        assert_eq!(out.skipped, 0);
        let attr = out.events()[0];
        assert!(matches!(
            attr.kind,
            MidiKind::NoteAttribute { key: k, attribute_type: 0x03, data: 0x1234 } if k == key(60)
        ));
        let note = out.events()[1];
        assert!(matches!(
            note.kind,
            MidiKind::NoteOn { key: k, velocity } if k == key(60) && velocity == MidiValue::from_u16(0x5678)
        ));
        assert_eq!(note.channel, channel(2));
        assert_eq!(note.group, group(1));
        assert_eq!(dec.group_dialect(1), GroupDialectKind::Midi2ChannelVoice);
    }

    #[test]
    fn midi2_note_on_velocity_zero_stays_note_on() {
        let mut dec = UmpDecoder::new();
        let w0 = midi2_w0(0, 0x9, 0, 60 << 8);
        let out = dec.decode_packet(&[w0, 0]);
        assert!(matches!(out.events()[0].kind, MidiKind::NoteOn { .. }));
    }

    #[test]
    fn decodes_per_note_controller_and_skips_undefined_registered() {
        let mut dec = UmpDecoder::new();
        // Registered per-note ctrl index 1 (Modulation) — defined.
        let defined = [midi2_w0(0, 0x0, 0, (60 << 8) | 1), 0x0000_1234];
        // Registered per-note ctrl index 4 — reserved → defined skip.
        let undefined = [midi2_w0(0, 0x0, 0, (60 << 8) | 4), 0x0000_0001];
        // Assignable per-note ctrl index 4 — allowed (no registry).
        let assignable = [midi2_w0(0, 0x1, 0, (60 << 8) | 4), 0x0000_0002];
        let mut words = Vec::new();
        words.extend_from_slice(&defined);
        words.extend_from_slice(&undefined);
        words.extend_from_slice(&assignable);
        let out = dec.decode_packet(&words);
        assert_eq!(out.event_count, 2);
        assert_eq!(out.skipped, 1);
        assert!(matches!(
            out.events()[0].kind,
            MidiKind::PerNoteControlChange { key: k, controller, value: 0x1234 }
                if k == key(60)
                    && controller.space == MidiControllerSpace::Registered
                    && controller.index == 1
        ));
        assert!(matches!(
            out.events()[1].kind,
            MidiKind::PerNoteControlChange { controller, value: 2, .. }
                if controller.space == MidiControllerSpace::Assignable
        ));
    }

    #[test]
    fn decodes_per_note_pitch_bend_and_management() {
        let mut dec = UmpDecoder::new();
        // Per-note pitch bend opcode 0x6, note 60, center value.
        let bend = [midi2_w0(0, 0x6, 0, 60 << 8), 0x8000_0000];
        // Per-note management opcode 0xF, note 60, D=1 S=0 → index16
        // low bits: D at bit1 → index16 = (60<<8)|0x02.
        let mgmt = [midi2_w0(0, 0xF, 0, (60 << 8) | 0x02), 0];
        let mut words = Vec::new();
        words.extend_from_slice(&bend);
        words.extend_from_slice(&mgmt);
        let out = dec.decode_packet(&words);
        assert_eq!(out.event_count, 2);
        assert_eq!(out.skipped, 0);
        assert!(matches!(
            out.events()[0].kind,
            MidiKind::PerNotePitchBend { key: k, value: 0 } if k == key(60)
        ));
        assert!(matches!(
            out.events()[1].kind,
            MidiKind::PerNoteManagement { key: k, detach: true, reset: false } if k == key(60)
        ));
    }

    #[test]
    fn decodes_registered_controller_14bit() {
        let mut dec = UmpDecoder::new();
        // RPN opcode 0x2: index16 = [r:1][bank:7][r:1][index:7] →
        // bank=1 at bits14..8, index=2 at bits6..0 → number 130.
        let index16 = (1u16 << 8) | 2u16;
        let w0 = midi2_w0(0, 0x2, 0, index16);
        let out = dec.decode_packet(&[w0, 0x0000_0042]);
        assert_eq!(out.event_count, 1);
        assert!(matches!(
            out.events()[0].kind,
            MidiKind::RegisteredController { space, number, value: 0x42 }
                if space == MidiControllerSpace::Registered && number.get() == ((1 << 7) | 2)
        ));
    }

    #[test]
    fn decodes_banked_program_change_only_when_bank_valid() {
        let mut dec = UmpDecoder::new();
        // Program 5, bank_msb 1, bank_lsb 2, B=1 → index16 bit0 = 1.
        // word1 = [r:8][program:7][r:1][bank_msb:7][r:1][bank_lsb:7]:
        // program bits30..24, msb bits14..8, lsb bits6..0.
        let w1 = (5u32 << 24) | (1u32 << 8) | 2u32;
        let out = dec.decode_packet(&[midi2_w0(0, 0xC, 0, 0x0001), w1]);
        assert!(matches!(
            out.events()[0].kind,
            MidiKind::BankedProgramChange { program, bank_msb, bank_lsb }
                if program.get() == 5 && bank_msb.get() == 1 && bank_lsb.get() == 2
        ));
        // B=0 → plain ProgramChange even if bank fields nonzero.
        let mut dec2 = UmpDecoder::new();
        let out2 = dec2.decode_packet(&[midi2_w0(0, 0xC, 0, 0x0000), w1]);
        assert!(matches!(
            out2.events()[0].kind,
            MidiKind::ProgramChange { .. }
        ));
    }

    #[test]
    fn mixed_dialects_in_one_group_are_skipped() {
        let mut dec = UmpDecoder::new();
        let midi1 = midi1_word((0x2 << 28) | (0x9 << 20), 60, 64);
        // Same group 0 now sends MT 0x4 → spec violation → skip.
        let midi2 = [midi2_w0(0, 0x9, 0, 60 << 8), 0x4000_0000];
        let mut words = vec![midi1];
        words.extend_from_slice(&midi2);
        // Different group 1 may use MT 0x4 freely.
        words.extend_from_slice(&[midi2_w0(1, 0x9, 0, 60 << 8), 0x4000_0000]);
        let out = dec.decode_packet(&words);
        assert_eq!(out.event_count, 2);
        assert_eq!(out.skipped, 1);
        assert_eq!(dec.group_dialect(0), GroupDialectKind::Midi1ChannelVoice);
        assert_eq!(dec.group_dialect(1), GroupDialectKind::Midi2ChannelVoice);
    }

    #[test]
    fn utility_timestamp_and_truncated_tail() {
        let mut dec = UmpDecoder::new();
        // Utility MT 0x0, status 0x2 (JR Timestamp), timestamp 0x1234.
        let ts = 0x0020_0000 | 0x1234;
        // A lone MT 0x4 word0 with no word1 → truncated tail skip.
        let lone = midi2_w0(0, 0x9, 0, 60 << 8);
        let out = dec.decode_packet(&[ts, lone]);
        assert_eq!(out.timestamp, Some(0x1234));
        assert_eq!(out.event_count, 0);
        assert_eq!(out.skipped, 1);
        assert_eq!(out.utility, 0);
    }

    #[test]
    fn undefined_opcode_and_utility_kinds_skip() {
        let mut dec = UmpDecoder::new();
        // Opcode 0x7 undefined; MT 0x1 system message; MT 0x3 data64.
        let undef = [midi2_w0(0, 0x7, 0, 0), 0];
        let system = 0x1000_0000 | (0x1 << 20) | 0xF8;
        let data64 = [0x3000_0000 | (0x3 << 20), 0x0000_0001];
        let mut words = Vec::new();
        words.extend_from_slice(&undef);
        words.push(system);
        words.extend_from_slice(&data64);
        // NOOP utility status 0x0 → utility count.
        words.push(0x0000_0000);
        let out = dec.decode_packet(&words);
        assert_eq!(out.event_count, 0);
        assert_eq!(out.skipped, 3);
        assert_eq!(out.utility, 1);
    }

    // ---- UMP encode ----

    /// Encodes `input` and decodes the emitted packets back through
    /// [`UmpDecoder`] — the encode/decode round-trip oracle. Pending
    /// attributes produce no words of their own; they ride their
    /// note's packet, so the decoded sequence matches the input
    /// attribute→note order.
    fn encode_decode_round_trip(input: &[MidiEvent]) -> (Vec<MidiEvent>, u32, usize) {
        let mut enc = UmpEncoder::new();
        let mut words = Vec::new();
        for event in input {
            match enc.encode(event, 0) {
                UmpEncode::Packet { words: packet } => words.extend_from_slice(&packet),
                UmpEncode::PendingAttribute | UmpEncode::Skipped => {}
            }
        }
        let mut dec = UmpDecoder::new();
        let decoded = dec.decode_packet(&words);
        (
            decoded.events().to_vec(),
            enc.skipped(),
            enc.pending_count(),
        )
    }

    #[test]
    fn encodes_shared_channel_voice_as_mt4() {
        let input = [
            ev(
                3,
                2,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: MidiValue::from_u16(0x5678),
                },
            ),
            ev(
                3,
                2,
                MidiKind::NoteOff {
                    key: key(60),
                    velocity: 0,
                },
            ),
            ev(
                15,
                15,
                MidiKind::ControlChange {
                    controller: MidiController::new(7).unwrap(),
                    value: 0x0001_2345,
                },
            ),
            ev(0, 0, MidiKind::PitchBend { value: -0x4000 }),
            ev(
                1,
                4,
                MidiKind::PolyPressure {
                    key: key(64),
                    pressure: u32::MAX,
                },
            ),
            ev(2, 9, MidiKind::ChannelPressure { pressure: 42 }),
            ev(
                0,
                1,
                MidiKind::ProgramChange {
                    program: MidiProgram::new(5).unwrap(),
                },
            ),
        ];
        let (decoded, skipped, pending) = encode_decode_round_trip(&input);
        assert_eq!(decoded, input);
        assert_eq!(skipped, 0);
        assert_eq!(pending, 0);
    }

    #[test]
    fn encodes_midi2_only_vocabulary() {
        let input = [
            ev(
                0,
                0,
                MidiKind::PerNoteControlChange {
                    key: key(60),
                    controller: PerNoteController {
                        space: MidiControllerSpace::Registered,
                        index: 1,
                    },
                    value: 0x0000_1234,
                },
            ),
            ev(
                0,
                0,
                MidiKind::PerNoteControlChange {
                    key: key(60),
                    controller: PerNoteController {
                        space: MidiControllerSpace::Assignable,
                        index: 200,
                    },
                    value: u32::MAX,
                },
            ),
            ev(
                4,
                3,
                MidiKind::PerNotePitchBend {
                    key: key(62),
                    value: i32::MIN,
                },
            ),
            ev(
                0,
                0,
                MidiKind::PerNoteManagement {
                    key: key(60),
                    detach: true,
                    reset: true,
                },
            ),
            ev(
                2,
                7,
                MidiKind::RegisteredController {
                    space: MidiControllerSpace::Registered,
                    number: MidiController14::new(0x1234).unwrap(),
                    value: 0xDEAD_BEEF,
                },
            ),
            ev(
                0,
                0,
                MidiKind::RegisteredController {
                    space: MidiControllerSpace::Assignable,
                    number: MidiController14::new(0x0002).unwrap(),
                    value: 9,
                },
            ),
            ev(
                1,
                5,
                MidiKind::BankedProgramChange {
                    program: MidiProgram::new(5).unwrap(),
                    bank_msb: MidiBankSelect::new(1).unwrap(),
                    bank_lsb: MidiBankSelect::new(2).unwrap(),
                },
            ),
        ];
        let (decoded, skipped, pending) = encode_decode_round_trip(&input);
        assert_eq!(decoded, input);
        assert_eq!(skipped, 0);
        assert_eq!(pending, 0);
    }

    #[test]
    fn note_attribute_merges_into_next_note_packet() {
        let mut enc = UmpEncoder::new();
        let attribute = ev(
            1,
            2,
            MidiKind::NoteAttribute {
                key: key(60),
                attribute_type: 0x03,
                data: 0x1234,
            },
        );
        assert_eq!(
            enc.encode(&attribute, 8),
            UmpEncode::PendingAttribute,
            "the attribute has no packet of its own"
        );
        assert!(enc.has_pending_attribute(group(1), channel(2), key(60), 8));
        assert!(!enc.has_pending_attribute(group(1), channel(2), key(60), 9));
        assert!(!enc.has_pending_attribute(group(1), channel(2), key(61), 8));
        let note = ev(
            1,
            2,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u16(0x5678),
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&note, 8) else {
            panic!("note must encode a packet");
        };
        // Decode the packet: attribute immediately before its note.
        let mut dec = UmpDecoder::new();
        let decoded = dec.decode_packet(&words);
        assert_eq!(decoded.event_count, 2);
        assert_eq!(decoded.skipped, 0);
        assert!(matches!(
            decoded.events()[0].kind,
            MidiKind::NoteAttribute { key: k, attribute_type: 0x03, data: 0x1234 } if k == key(60)
        ));
        assert!(matches!(
            decoded.events()[1].kind,
            MidiKind::NoteOn { key: k, .. } if k == key(60)
        ));
        assert_eq!(enc.pending_count(), 0);
        assert_eq!(enc.skipped(), 0);
    }

    #[test]
    fn note_attribute_targets_only_its_own_key() {
        let mut enc = UmpEncoder::new();
        let attribute = ev(
            0,
            0,
            MidiKind::NoteAttribute {
                key: key(60),
                attribute_type: 0x01,
                data: 7,
            },
        );
        let _ = enc.encode(&attribute, 0);
        // A note on a different key must not consume the attribute.
        let other = ev(
            0,
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: 0,
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&other, 0) else {
            panic!("note must encode a packet");
        };
        assert_eq!(words[0] & 0xFF, 0, "no attribute type merged");
        assert_eq!(enc.pending_count(), 1);
        // The matching note still finds it.
        let note = ev(
            0,
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&note, 0) else {
            panic!("note must encode a packet");
        };
        assert_eq!(words[0] & 0xFF, 0x01);
        assert_eq!(words[1] & 0xFFFF, 7);
        assert_eq!(enc.pending_count(), 0);
    }

    #[test]
    fn pending_attribute_expires_across_frame_offsets() {
        let mut enc = UmpEncoder::new();
        let attribute = ev(
            0,
            0,
            MidiKind::NoteAttribute {
                key: key(60),
                attribute_type: 0x02,
                data: 9,
            },
        );
        assert_eq!(enc.encode(&attribute, 0), UmpEncode::PendingAttribute);
        // The note arrives at a different offset — the attribute's
        // same-timestamp window has passed: counted skip, clean note.
        let note = ev(
            0,
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: 0,
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&note, 8) else {
            panic!("note must encode a packet");
        };
        assert_eq!(words[0] & 0xFF, 0, "expired attribute must not merge");
        assert_eq!(enc.skipped(), 1);
        assert_eq!(enc.pending_count(), 0);
        // A same-offset pair still merges.
        let attribute = ev(
            0,
            0,
            MidiKind::NoteAttribute {
                key: key(62),
                attribute_type: 0x01,
                data: 4,
            },
        );
        let _ = enc.encode(&attribute, 16);
        let note = ev(
            0,
            0,
            MidiKind::NoteOn {
                key: key(62),
                velocity: 0,
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&note, 16) else {
            panic!("note must encode a packet");
        };
        assert_eq!(words[0] & 0xFF, 0x01);
        assert_eq!(enc.skipped(), 1);
    }

    /// Spec vector for MT `0x4` opcode `0xC` (M2-104-UM v1.1.2
    /// §7.4.9, Figure 64): word1 = `[r:1][program:7][r:8][r:1]
    /// [bank_msb:7][r:1][bank_lsb:7]` — program 5, bank MSB 1,
    /// bank LSB 2, Bank Valid → `0x0500_0102`. The expected words are
    /// derived from the published figure, not from this codec, so
    /// encoder and decoder cannot share a lane mistake.
    #[test]
    fn banked_program_change_matches_figure_64_spec_vector() {
        let mut enc = UmpEncoder::new();
        let banked = ev(
            0,
            0,
            MidiKind::BankedProgramChange {
                program: MidiProgram::new(5).unwrap(),
                bank_msb: MidiBankSelect::new(1).unwrap(),
                bank_lsb: MidiBankSelect::new(2).unwrap(),
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&banked, 0) else {
            panic!("banked program change must encode a packet");
        };
        // word0: MT 0x4 | group 0 | opcode 0xC | channel 0 |
        // index16 [r:8][flags:7][B:1] with Bank Valid set.
        assert_eq!(words[0], 0x40C0_0001);
        assert_eq!(words[1], 0x0500_0102, "Figure 64 word1 layout");
        let mut dec = UmpDecoder::new();
        let decoded = dec.decode_packet(&words);
        assert_eq!(decoded.event_count, 1);
        assert_eq!(
            decoded.events()[0],
            banked,
            "the spec vector must decode back to the same canonical event"
        );
        // Bank Valid clear: bank fields are zero per §7.4.9.
        let plain = ev(
            0,
            0,
            MidiKind::ProgramChange {
                program: MidiProgram::new(5).unwrap(),
            },
        );
        let UmpEncode::Packet { words } = enc.encode(&plain, 0) else {
            panic!("program change must encode a packet");
        };
        assert_eq!(words[0], 0x40C0_0000);
        assert_eq!(words[1], 0x0500_0000);
    }

    #[test]
    fn encode_skips_unencodable_vocabulary() {
        let mut enc = UmpEncoder::new();
        // NoteExpression is plugin-ABI vocabulary — no UMP form.
        let expression = ev(
            0,
            0,
            MidiKind::NoteExpression {
                key: key(60),
                note_id: None,
                kind: NoteExpressionKind::Volume,
                value: NoteExpressionValue::new(1.0).unwrap(),
            },
        );
        assert_eq!(enc.encode(&expression, 0), UmpEncode::Skipped);
        // A reserved registered per-note controller index skips too.
        let reserved = ev(
            0,
            0,
            MidiKind::PerNoteControlChange {
                key: key(60),
                controller: PerNoteController {
                    space: MidiControllerSpace::Registered,
                    index: 4,
                },
                value: 1,
            },
        );
        assert_eq!(enc.encode(&reserved, 0), UmpEncode::Skipped);
        assert_eq!(enc.skipped(), 2);
        assert_eq!(enc.pending_count(), 0);
    }

    #[test]
    fn pending_attribute_displacement_and_overflow_are_counted() {
        let mut enc = UmpEncoder::new();
        let attr = |data: u16| {
            ev(
                0,
                0,
                MidiKind::NoteAttribute {
                    key: key(60),
                    attribute_type: 0x02,
                    data,
                },
            )
        };
        assert_eq!(enc.encode(&attr(1), 0), UmpEncode::PendingAttribute);
        // Same target again before its note — the first attribute is
        // displaced: counted loss, latest wins.
        assert_eq!(enc.encode(&attr(2), 0), UmpEncode::PendingAttribute);
        assert_eq!(enc.skipped(), 1);
        assert_eq!(enc.pending_count(), 1);
        // Overflow: fill the remaining table with distinct targets —
        // keys 0..8 never collide with the held key-60 attribute.
        'fill: for group in 0..16_u8 {
            for channel in 0..16_u8 {
                for note in 0..8_u8 {
                    if enc.pending_count() >= UMP_PENDING_ATTRIBUTE_CAPACITY {
                        break 'fill;
                    }
                    let event = ev(
                        group,
                        channel,
                        MidiKind::NoteAttribute {
                            key: key(note),
                            attribute_type: 0x01,
                            data: 0,
                        },
                    );
                    let _ = enc.encode(&event, 0);
                }
            }
        }
        assert_eq!(enc.pending_count(), UMP_PENDING_ATTRIBUTE_CAPACITY);
        // One more distinct attribute overflows → counted skip.
        let overflow = ev(
            15,
            15,
            MidiKind::NoteAttribute {
                key: key(127),
                attribute_type: 0x01,
                data: 0,
            },
        );
        assert_eq!(enc.encode(&overflow, 0), UmpEncode::Skipped);
        assert!(enc.skipped() > 1);
    }

    #[test]
    fn reset_clears_pending_and_skips() {
        let mut enc = UmpEncoder::new();
        let attribute = ev(
            0,
            0,
            MidiKind::NoteAttribute {
                key: key(60),
                attribute_type: 0x01,
                data: 0,
            },
        );
        let _ = enc.encode(&attribute, 0);
        let expression = ev(
            0,
            0,
            MidiKind::NoteExpression {
                key: key(60),
                note_id: None,
                kind: NoteExpressionKind::Volume,
                value: NoteExpressionValue::new(1.0).unwrap(),
            },
        );
        let _ = enc.encode(&expression, 0);
        assert_eq!(enc.pending_count(), 1);
        assert_eq!(enc.skipped(), 1);
        enc.reset();
        assert_eq!(enc.pending_count(), 0);
        assert_eq!(enc.skipped(), 0);
        assert!(!enc.has_pending_attribute(group(0), channel(0), key(60), 0));
    }

    // ---- MPE allocator ----

    fn test_zone(members: &[u8]) -> MpeZone {
        let mut set = ChannelSet::new();
        for &m in members {
            set.insert(channel(m));
        }
        MpeZone::new(MpeZoneId(7), channel(0), set).unwrap()
    }

    #[test]
    fn mpe_allocates_lowest_free_member_channel() {
        let zone = test_zone(&[1, 2, 3]);
        let mut alloc = MpeAllocator::new(zone, MpeExhaustionPolicy::RejectNew).unwrap();
        let a = alloc.allocate(key(60)).unwrap();
        let b = alloc.allocate(key(64)).unwrap();
        assert_eq!(a.allocation.member_channel, channel(1));
        assert_eq!(b.allocation.member_channel, channel(2));
        assert_eq!(alloc.channel_of(key(60)), Some(channel(1)));
        // Idempotent re-allocation.
        let again = alloc.allocate(key(60)).unwrap();
        assert_eq!(again.allocation.member_channel, channel(1));
        assert_eq!(again.displaced, None);
        assert_eq!(alloc.active_count(), 2);
    }

    #[test]
    fn mpe_reject_new_on_exhaustion() {
        let zone = test_zone(&[1, 2]);
        let mut alloc = MpeAllocator::new(zone, MpeExhaustionPolicy::RejectNew).unwrap();
        alloc.allocate(key(60)).unwrap();
        alloc.allocate(key(64)).unwrap();
        assert_eq!(alloc.allocate(key(67)), Err(MpeAllocError::Exhausted));
        // Release frees the channel for reuse.
        assert!(alloc.release(key(60)));
        let c = alloc.allocate(key(67)).unwrap();
        assert_eq!(c.allocation.member_channel, channel(1));
    }

    #[test]
    fn mpe_steal_oldest_reports_displaced() {
        let zone = test_zone(&[1, 2]);
        let mut alloc = MpeAllocator::new(zone, MpeExhaustionPolicy::StealOldest).unwrap();
        alloc.allocate(key(60)).unwrap();
        alloc.allocate(key(64)).unwrap();
        let stolen = alloc.allocate(key(67)).unwrap();
        // Oldest binding (key 60 on channel 1) displaced.
        assert_eq!(
            stolen.displaced,
            Some(MpeAllocation {
                zone_id: MpeZoneId(7),
                member_channel: channel(1),
                note: key(60),
            })
        );
        assert_eq!(stolen.allocation.member_channel, channel(1));
        assert_eq!(stolen.allocation.note, key(67));
        assert_eq!(alloc.channel_of(key(60)), None);
        assert_eq!(alloc.channel_of(key(64)), Some(channel(2)));
    }

    #[test]
    fn mpe_zone_validation() {
        assert!(MpeZone::new(MpeZoneId(0), channel(0), ChannelSet::new()).is_err());
        let mut members = ChannelSet::new();
        members.insert(channel(0));
        assert!(MpeZone::new(MpeZoneId(0), channel(0), members).is_err());
    }

    // ---- transcode_to_midi1 ----

    fn ev(g: u8, c: u8, kind: MidiKind) -> MidiEvent {
        MidiEvent {
            group: group(g),
            channel: channel(c),
            kind,
        }
    }

    #[test]
    fn transcode_passthrough_is_exact() {
        let input = [
            ev(
                0,
                3,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: MidiValue::from_u7(100),
                },
            ),
            ev(
                0,
                3,
                MidiKind::NoteOff {
                    key: key(60),
                    velocity: MidiValue::from_u7(64),
                },
            ),
            ev(
                0,
                3,
                MidiKind::ControlChange {
                    controller: MidiController::new(7).unwrap(),
                    value: MidiValue::from_u7(55),
                },
            ),
            ev(
                0,
                3,
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u14(0x2345),
                },
            ),
            ev(
                0,
                3,
                MidiKind::PolyPressure {
                    key: key(60),
                    pressure: MidiValue::from_u7(90),
                },
            ),
            ev(
                0,
                3,
                MidiKind::ChannelPressure {
                    pressure: MidiValue::from_u7(33),
                },
            ),
            ev(
                0,
                3,
                MidiKind::ProgramChange {
                    program: MidiProgram::new(9).unwrap(),
                },
            ),
        ];
        let mut out = [MidiEvent::PLACEHOLDER; 8];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.fidelity, MidiFidelity::Exact);
        assert_eq!(report.output_count, 7);
        assert_eq!(report.losses_total, 0);
        assert_eq!(&out[..7], &input[..]);
    }

    /// Wide UMP-sourced values that exceed the MIDI 1.0 wire width
    /// quantize round-to-nearest into range — graded `Narrowed` with
    /// a `PrecisionNarrowed` loss naming the field. Nothing passes
    /// through as `Exact`.
    #[test]
    fn transcode_wide_values_quantize_with_precision_loss() {
        let wide_u7 = MidiValue::from_u16(0x4000);
        let wide_cc = 0xDEAD_BEEF;
        let wide_bend = MidiValue::bend_from_u32(0x4000_0001);
        let input = [
            ev(
                0,
                0,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: wide_u7,
                },
            ),
            ev(
                0,
                0,
                MidiKind::NoteOff {
                    key: key(60),
                    velocity: wide_u7,
                },
            ),
            ev(
                0,
                0,
                MidiKind::ControlChange {
                    controller: MidiController::new(11).unwrap(),
                    value: wide_cc,
                },
            ),
            ev(0, 0, MidiKind::PitchBend { value: wide_bend }),
            ev(
                0,
                0,
                MidiKind::PolyPressure {
                    key: key(60),
                    pressure: wide_cc,
                },
            ),
            ev(0, 0, MidiKind::ChannelPressure { pressure: wide_cc }),
        ];
        let mut out = [MidiEvent::PLACEHOLDER; 8];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.output_count, 6);
        assert_eq!(report.fidelity, MidiFidelity::Narrowed);
        assert_eq!(report.losses_total, 6);
        // Every emitted value equals the round-to-nearest MIDI 1.0
        // quantization of its input — deterministic, never the raw
        // wide value.
        let expect_u7 = MidiValue::from_u7(MidiValue::as_u7(wide_u7));
        assert!(matches!(
            out[0].kind,
            MidiKind::NoteOn { velocity, .. } if velocity == expect_u7
        ));
        assert!(matches!(
            out[1].kind,
            MidiKind::NoteOff { velocity, .. } if velocity == expect_u7
        ));
        let expect_cc = MidiValue::from_u7(MidiValue::as_u7(wide_cc));
        assert!(matches!(
            out[2].kind,
            MidiKind::ControlChange { value, .. } if value == expect_cc
        ));
        let expect_bend = MidiValue::bend_from_u14(MidiValue::bend_as_u14(wide_bend));
        assert!(matches!(
            out[3].kind,
            MidiKind::PitchBend { value } if value == expect_bend
        ));
        assert!(matches!(
            out[4].kind,
            MidiKind::PolyPressure { pressure, .. } if pressure == expect_cc
        ));
        assert!(matches!(
            out[5].kind,
            MidiKind::ChannelPressure { pressure } if pressure == expect_cc
        ));
        // Each event recorded exactly one PrecisionNarrowed loss with
        // the right field.
        let losses: Vec<_> = report.losses().collect();
        assert_eq!(
            losses,
            vec![
                MidiConversionLoss::PrecisionNarrowed {
                    field: MidiField::VelocityPressure
                },
                MidiConversionLoss::PrecisionNarrowed {
                    field: MidiField::VelocityPressure
                },
                MidiConversionLoss::PrecisionNarrowed {
                    field: MidiField::ControllerValue
                },
                MidiConversionLoss::PrecisionNarrowed {
                    field: MidiField::PitchBendValue
                },
                MidiConversionLoss::PrecisionNarrowed {
                    field: MidiField::VelocityPressure
                },
                MidiConversionLoss::PrecisionNarrowed {
                    field: MidiField::VelocityPressure
                },
            ]
        );
    }

    /// Boundary check: values already inside the MIDI 1.0 wire width
    /// — including the 7-bit/14-bit endpoints — stay `Exact`.
    #[test]
    fn transcode_midi1_range_values_stay_exact() {
        let input = [
            ev(
                0,
                0,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: MidiValue::from_u7(0),
                },
            ),
            ev(
                0,
                0,
                MidiKind::NoteOn {
                    key: key(61),
                    velocity: MidiValue::from_u7(127),
                },
            ),
            ev(
                0,
                0,
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u14(0),
                },
            ),
            ev(
                0,
                0,
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u14(0x3FFF),
                },
            ),
            ev(
                0,
                0,
                MidiKind::ControlChange {
                    controller: MidiController::new(1).unwrap(),
                    value: u32::MAX, // == from_u7(127): representable
                },
            ),
        ];
        let mut out = [MidiEvent::PLACEHOLDER; 8];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.fidelity, MidiFidelity::Exact);
        assert_eq!(report.losses_total, 0);
        assert_eq!(&out[..5], &input[..]);
    }

    #[test]
    fn transcode_banked_program_change_expands_to_three() {
        let input = [ev(
            0,
            0,
            MidiKind::BankedProgramChange {
                program: MidiProgram::new(5).unwrap(),
                bank_msb: MidiBankSelect::new(1).unwrap(),
                bank_lsb: MidiBankSelect::new(2).unwrap(),
            },
        )];
        let mut out = [MidiEvent::PLACEHOLDER; 4];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.fidelity, MidiFidelity::Exact);
        assert_eq!(report.output_count, 3);
        assert!(matches!(
            out[0].kind,
            MidiKind::ControlChange { controller, value }
                if controller == MidiController::BANK_MSB && value == MidiValue::from_u7(1)
        ));
        assert!(matches!(
            out[1].kind,
            MidiKind::ControlChange { controller, value }
                if controller == MidiController::BANK_LSB && value == MidiValue::from_u7(2)
        ));
        assert!(matches!(
            out[2].kind,
            MidiKind::ProgramChange { program } if program.get() == 5
        ));
    }

    #[test]
    fn transcode_per_note_without_allocation_drops_with_loss() {
        let input = [ev(
            0,
            0,
            MidiKind::PerNoteControlChange {
                key: key(60),
                controller: PerNoteController {
                    space: MidiControllerSpace::Registered,
                    index: 1,
                },
                value: 0x1234,
            },
        )];
        let mut out = [MidiEvent::PLACEHOLDER; 4];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.output_count, 0);
        assert_eq!(report.fidelity, MidiFidelity::Unsupported);
        assert_eq!(report.losses_total, 1);
        assert_eq!(
            report.losses().next(),
            Some(MidiConversionLoss::PerNoteToChannel { allocation: None })
        );
    }

    #[test]
    fn transcode_per_note_with_allocation_lowers_to_member_channel() {
        let zone = test_zone(&[4, 5]);
        let mut alloc = MpeAllocator::new(zone, MpeExhaustionPolicy::RejectNew).unwrap();
        alloc.allocate(key(60)).unwrap();
        // CC value already inside 7-bit canonical range → remap loss
        // only; per-note bend is 32-bit-sourced → also quantizes.
        let input = [
            ev(
                0,
                0,
                MidiKind::PerNoteControlChange {
                    key: key(60),
                    controller: PerNoteController {
                        space: MidiControllerSpace::Registered,
                        index: 1,
                    },
                    value: MidiValue::from_u7(100),
                },
            ),
            ev(
                0,
                0,
                MidiKind::PerNotePitchBend {
                    key: key(60),
                    value: MidiValue::bend_from_u32(0x4000_0001),
                },
            ),
        ];
        let mut out = [MidiEvent::PLACEHOLDER; 4];
        let report = transcode_to_midi1(&input, Some(&alloc), &mut out);
        assert_eq!(report.output_count, 2);
        assert_eq!(report.fidelity, MidiFidelity::Lossy);
        // Both land on member channel 4 (first allocated); the in-range
        // CC value survives verbatim, the bend is the 14-bit
        // quantization of its 32-bit input.
        assert_eq!(out[0].channel, channel(4));
        assert!(matches!(
            out[0].kind,
            MidiKind::ControlChange { controller, value }
                if controller.get() == 1 && value == MidiValue::from_u7(100)
        ));
        assert_eq!(out[1].channel, channel(4));
        let expect_bend = MidiValue::bend_from_u14(MidiValue::bend_as_u14(
            MidiValue::bend_from_u32(0x4000_0001),
        ));
        assert!(matches!(
            out[1].kind,
            MidiKind::PitchBend { value } if value == expect_bend
        ));
        // Event 1 records only the remap; event 2 records remap +
        // precision narrowing — three losses total.
        assert_eq!(report.losses_total, 3);
        let losses: Vec<_> = report.losses().collect();
        assert_eq!(
            losses[0],
            MidiConversionLoss::PerNoteToChannel {
                allocation: Some(MpeZoneId(7))
            }
        );
        assert_eq!(
            losses[1],
            MidiConversionLoss::PerNoteToChannel {
                allocation: Some(MpeZoneId(7))
            }
        );
        assert_eq!(
            losses[2],
            MidiConversionLoss::PrecisionNarrowed {
                field: MidiField::PitchBendValue
            }
        );
    }

    #[test]
    fn transcode_unsupported_kinds_drop_with_opcode_loss() {
        let input = [
            ev(
                0,
                0,
                MidiKind::PerNoteManagement {
                    key: key(60),
                    detach: true,
                    reset: false,
                },
            ),
            ev(
                0,
                0,
                MidiKind::NoteAttribute {
                    key: key(60),
                    attribute_type: 0x03,
                    data: 0x100,
                },
            ),
            ev(
                0,
                0,
                MidiKind::RegisteredController {
                    space: MidiControllerSpace::Registered,
                    number: MidiController14::new(130).unwrap(),
                    value: 1,
                },
            ),
            ev(
                0,
                0,
                MidiKind::NoteExpression {
                    key: key(60),
                    note_id: None,
                    kind: NoteExpressionKind::Volume,
                    value: NoteExpressionValue::new(0.5).unwrap(),
                },
            ),
        ];
        let mut out = [MidiEvent::PLACEHOLDER; 4];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.output_count, 0);
        assert_eq!(report.fidelity, MidiFidelity::Unsupported);
        assert_eq!(report.losses_total, 4);
        let losses: Vec<_> = report.losses().collect();
        assert_eq!(
            losses[0],
            MidiConversionLoss::UnsupportedMessage { opcode: 0xF }
        );
        assert_eq!(losses[1], MidiConversionLoss::AttributeDropped);
        assert_eq!(
            losses[2],
            MidiConversionLoss::UnsupportedMessage { opcode: 0x2 }
        );
        assert_eq!(
            losses[3],
            MidiConversionLoss::UnsupportedMessage { opcode: 0xFF }
        );
    }

    #[test]
    fn transcode_output_truncation_is_counted() {
        let input = [
            ev(
                0,
                0,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: MidiValue::from_u7(1),
                },
            ),
            ev(
                0,
                0,
                MidiKind::BankedProgramChange {
                    program: MidiProgram::new(1).unwrap(),
                    bank_msb: MidiBankSelect::new(0).unwrap(),
                    bank_lsb: MidiBankSelect::new(0).unwrap(),
                },
            ),
            ev(
                0,
                0,
                MidiKind::NoteOff {
                    key: key(60),
                    velocity: MidiValue::from_u7(0),
                },
            ),
        ];
        // Room for exactly the first event + nothing else.
        let mut out = [MidiEvent::PLACEHOLDER; 1];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.output_count, 1);
        assert_eq!(report.unprocessed, 2);
        assert_eq!(report.input_count, 3);
    }

    /// Issue #317 acceptance (b): one packet's events keep wire order —
    /// same-frame causal order is the decode order, never reordered,
    /// across groups and message types.
    #[test]
    fn same_frame_events_preserve_wire_order() {
        let mut dec = UmpDecoder::new();
        // g0 MT0x2 note-on(60,v100); g1 MT0x4 note-on(64,v0x4000);
        // g0 MT0x2 CC7=42 — one packet, one frame.
        let non = midi1_word((0x2 << 28) | (0x9 << 20), 60, 100);
        let non2_w0 = midi2_w0(1, 0x9, 0, 64 << 8);
        let non2_w1 = 0x4000u32 << 16;
        let cc = midi1_word((0x2 << 28) | (0xB << 20), 7, 42);
        let out = dec.decode_packet(&[non, non2_w0, non2_w1, cc]);
        assert_eq!(out.event_count, 3);
        assert_eq!(out.skipped, 0);
        assert!(matches!(
            out.events()[0].kind,
            MidiKind::NoteOn { key: k, .. } if k == key(60)
        ));
        assert_eq!(out.events()[0].group, group(0));
        assert!(matches!(
            out.events()[1].kind,
            MidiKind::NoteOn { key: k, velocity }
                if k == key(64) && velocity == MidiValue::from_u16(0x4000)
        ));
        assert_eq!(out.events()[1].group, group(1));
        assert!(matches!(
            out.events()[2].kind,
            MidiKind::ControlChange { controller, value }
                if controller.get() == 7 && value == MidiValue::from_u7(42)
        ));
        assert_eq!(out.events()[2].group, group(0));
    }

    /// Issue #317 acceptance fixture: one deterministic pass through
    /// the conversion boundary — UMP decode → MPE allocation →
    /// explicit transcode to MIDI 1.0 with fidelity/loss accounting.
    /// Covers (a) dialect decode, (b-f)-adjacent ordering via decode
    /// order, (d) zone allocation, (f) defined skip + counter, the
    /// value-quantization half of (g) — reported loss with no silent
    /// drop/retarget. The runtime halves of (g) — RT `NoAlloc` and the
    /// bounded decode/loss queues — live in the `rt_*`/`bounded`
    /// fixtures below; (c) identity release and (e) note-off priority
    /// live in `midi.rs`, `event.rs`, `transport_bridge.rs` and the
    /// bridge wiring tests.
    #[test]
    fn scenario_midi2_per_note_stream_lowers_through_mpe() {
        let mut dec = UmpDecoder::new();
        // group 3 MT0x4: note-on(60), registered per-note CC (index 1
        // — CC-mappable), per-note pitch bend, note-off(60), one
        // undefined opcode.
        let note_on = [midi2_w0(3, 0x9, 1, 60 << 8), 0x4000u32 << 16];
        let pcc = [midi2_w0(3, 0x0, 1, (60 << 8) | 1), 0x1234];
        let ppb = [midi2_w0(3, 0x6, 1, 60 << 8), 0x1234_5678];
        let note_off = [midi2_w0(3, 0x8, 1, 60 << 8), 0];
        let undef = [midi2_w0(3, 0x7, 1, 0), 0];
        let words = [
            note_on[0],
            note_on[1],
            pcc[0],
            pcc[1],
            ppb[0],
            ppb[1],
            note_off[0],
            note_off[1],
            undef[0],
            undef[1],
        ];
        let decoded = dec.decode_packet(&words);
        assert_eq!(decoded.event_count, 4);
        assert_eq!(decoded.skipped, 1);
        assert_eq!(dec.group_dialect(3), GroupDialectKind::Midi2ChannelVoice);

        // MPE zone: master 0, members {4,5}; note 60 binds channel 4.
        let zone = test_zone(&[4, 5]);
        let mut alloc = MpeAllocator::new(zone, MpeExhaustionPolicy::RejectNew).unwrap();
        alloc.allocate(key(60)).unwrap();

        let mut out = [MidiEvent::PLACEHOLDER; 8];
        let report = transcode_to_midi1(decoded.events(), Some(&alloc), &mut out);
        assert_eq!(report.input_count, 4);
        assert_eq!(report.output_count, 4);
        assert_eq!(report.unprocessed, 0);
        assert_eq!(report.fidelity, MidiFidelity::Lossy);
        // Channel-voice events keep their channel; the 16-bit
        // note-on velocity quantizes to 7-bit (Narrowed +
        // PrecisionNarrowed) while the in-range note-off stays exact.
        assert_eq!(out[0].channel, channel(1));
        let expect_vel = MidiValue::from_u7(MidiValue::as_u7(MidiValue::from_u16(0x4000)));
        assert!(matches!(
            out[0].kind,
            MidiKind::NoteOn { velocity, .. } if velocity == expect_vel
        ));
        assert_eq!(out[3].channel, channel(1));
        assert!(matches!(
            out[3].kind,
            MidiKind::NoteOff { velocity, .. } if velocity == 0
        ));
        // Per-note messages lower onto the allocated member channel;
        // both 32-bit values quantize into the MIDI 1.0 analog range.
        assert_eq!(out[1].channel, channel(4));
        let expect_cc = MidiValue::from_u7(MidiValue::as_u7(0x1234));
        assert!(matches!(
            out[1].kind,
            MidiKind::ControlChange { controller, value }
                if controller.get() == 1 && value == expect_cc
        ));
        assert_eq!(out[2].channel, channel(4));
        let expect_bend = MidiValue::bend_from_u14(MidiValue::bend_as_u14(
            MidiValue::bend_from_u32(0x1234_5678),
        ));
        assert!(matches!(
            out[2].kind,
            MidiKind::PitchBend { value } if value == expect_bend
        ));
        // note-on narrowing + per-note remap/narrow pairs = 5 losses.
        assert_eq!(report.losses_total, 5);
        let losses: Vec<_> = report.losses().collect();
        assert_eq!(
            losses[0],
            MidiConversionLoss::PrecisionNarrowed {
                field: MidiField::VelocityPressure
            }
        );
        assert_eq!(
            losses[1],
            MidiConversionLoss::PerNoteToChannel {
                allocation: Some(MpeZoneId(7))
            }
        );
        assert_eq!(
            losses[2],
            MidiConversionLoss::PrecisionNarrowed {
                field: MidiField::ControllerValue
            }
        );
        assert_eq!(
            losses[3],
            MidiConversionLoss::PerNoteToChannel {
                allocation: Some(MpeZoneId(7))
            }
        );
        assert_eq!(
            losses[4],
            MidiConversionLoss::PrecisionNarrowed {
                field: MidiField::PitchBendValue
            }
        );
    }

    // ---- Issue #317 (g): RT NoAlloc + bounded-queue fixtures ----

    /// RT contract: packet decode is bounded integer work writing
    /// only into the fixed [`UmpDecode`] buffer — no allocation.
    #[test]
    fn rt_ump_decode_no_alloc() {
        let mut dec = UmpDecoder::new();
        // Mixed packet: MT0x4 note-on carrying an attribute (group 0),
        // MT0x2 CC (group 1 — separate dialect), a JR Timestamp
        // utility, and an undefined MT0x4 opcode (defined skip).
        let words = [
            midi2_w0(0, 0x9, 0, (60 << 8) | 0x03),
            0x5678_1234,
            midi1_word((0x2 << 28) | (1 << 24) | (0xB << 20), 7, 42),
            0x0020_00AB,
            midi2_w0(2, 0x7, 0, 0),
            0,
        ];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let out = dec.decode_packet(&words);
            core::hint::black_box((out.event_count, out.skipped, out.timestamp, out.utility))
        });
    }

    #[test]
    fn rt_message_framing_no_alloc_handles_every_mt_width() {
        let widths = [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4];
        let mut words = Vec::new();
        for (mt, width) in widths.into_iter().enumerate() {
            words.push(u32::try_from(mt).unwrap() << 28);
            words.extend(std::iter::repeat_n(0, width - 1));
        }
        let mut decoder = UmpDecoder::new();
        let mut sizes = [0; 16];
        let mut index = 0;
        assert_no_alloc::assert_no_alloc(|| {
            decoder.visit_messages(&words, |message, decoded| {
                sizes[index] = message.len();
                index += 1;
                core::hint::black_box(decoded);
            });
        });
        assert_eq!(index, 16);
        assert_eq!(sizes, widths);
    }

    /// RT contract: `encode` scans only the fixed pending-attribute
    /// table — no allocation, including the pending/displacement and
    /// counted-skip paths.
    #[test]
    fn rt_ump_encode_no_alloc() {
        let mut enc = UmpEncoder::new();
        let events = [
            ev(
                0,
                0,
                MidiKind::NoteAttribute {
                    key: key(60),
                    attribute_type: 0x03,
                    data: 0x1234,
                },
            ),
            ev(
                0,
                0,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: MidiValue::from_u16(0x5678),
                },
            ),
            ev(
                1,
                2,
                MidiKind::PerNoteControlChange {
                    key: key(64),
                    controller: PerNoteController {
                        space: MidiControllerSpace::Registered,
                        index: 1,
                    },
                    value: 0x1234,
                },
            ),
            ev(
                0,
                0,
                MidiKind::ControlChange {
                    controller: MidiController::new(7).unwrap(),
                    value: 42,
                },
            ),
            // Unencodable kind — the counted-skip path stays in-window.
            ev(
                0,
                0,
                MidiKind::NoteExpression {
                    key: key(60),
                    note_id: None,
                    kind: NoteExpressionKind::Volume,
                    value: NoteExpressionValue::new(1.0).unwrap(),
                },
            ),
        ];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let mut touched = 0u32;
            for event in &events {
                if let UmpEncode::Packet { words } = enc.encode(event, 0) {
                    touched ^= words[0] ^ words[1];
                }
            }
            core::hint::black_box((touched, enc.skipped(), enc.pending_count()))
        });
    }

    /// RT contract: zone allocation/release is a bounded 16-slot
    /// scan — no allocation.
    #[test]
    fn rt_mpe_allocator_no_alloc() {
        let zone = test_zone(&[1, 2, 3]);
        let mut alloc = MpeAllocator::new(zone, MpeExhaustionPolicy::StealOldest).unwrap();
        let _ = assert_no_alloc::assert_no_alloc(|| {
            for note in 0..16u8 {
                let _ = alloc.allocate(key(note));
            }
            // Exhaustion under StealOldest displaces the oldest.
            let outcome = alloc.allocate(key(99)).unwrap();
            core::hint::black_box(outcome.displaced);
            let _ = alloc.release(key(60));
            let released = alloc.release_all();
            core::hint::black_box(released)
        });
    }

    /// RT contract: `transcode_to_midi1` writes only into `out` and
    /// its fixed report — no allocation, including the loss-recording
    /// path.
    #[test]
    fn rt_transcode_to_midi1_no_alloc() {
        let input = [
            ev(
                0,
                3,
                MidiKind::NoteOn {
                    key: key(60),
                    velocity: MidiValue::from_u16(0x5678),
                },
            ),
            ev(
                0,
                3,
                MidiKind::PerNoteControlChange {
                    key: key(60),
                    controller: PerNoteController {
                        space: MidiControllerSpace::Registered,
                        index: 1,
                    },
                    value: 0x1234,
                },
            ),
            ev(
                0,
                3,
                MidiKind::NoteAttribute {
                    key: key(60),
                    attribute_type: 0x03,
                    data: 0x1234,
                },
            ),
            ev(
                0,
                3,
                MidiKind::BankedProgramChange {
                    program: MidiProgram::new(5).unwrap(),
                    bank_msb: MidiBankSelect::new(1).unwrap(),
                    bank_lsb: MidiBankSelect::new(2).unwrap(),
                },
            ),
        ];
        let mut out = [MidiEvent::PLACEHOLDER; 8];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let report = transcode_to_midi1(&input, None, &mut out);
            core::hint::black_box((report.losses_total, report.output_count))
        });
    }

    /// (g) bounded queue: one packet's decoded events are capped at
    /// [`UMP_DECODE_EVENT_CAPACITY`]; the overflow is a counted skip
    /// and an attribute→note pair is never split across the bound.
    #[test]
    fn decode_event_capacity_is_bounded_and_counted() {
        let mut dec = UmpDecoder::new();
        // Five MT0x4 note-ons each carrying an attribute want 10
        // events; capacity 8 keeps four intact pairs and counts the
        // fifth message as one skip.
        let mut words = Vec::with_capacity(10);
        for _ in 0..5 {
            words.push(midi2_w0(0, 0x9, 0, (60 << 8) | 0x03));
            words.push(0x5678_1234);
        }
        let out = dec.decode_packet(&words);
        assert_eq!(out.event_count, UMP_DECODE_EVENT_CAPACITY);
        assert_eq!(out.skipped, 1);
        for pair in out.events().as_chunks::<2>().0 {
            assert!(matches!(pair[0].kind, MidiKind::NoteAttribute { .. }));
            assert!(matches!(pair[1].kind, MidiKind::NoteOn { .. }));
        }
    }

    /// (g) bounded queue: [`MidiConversionReport`] retains at most
    /// [`MIDI_CONVERSION_LOSS_CAPACITY`] samples while
    /// `losses_total` counts every recorded loss.
    #[test]
    fn transcode_loss_samples_bounded_total_counted() {
        // 20 unallocated per-note CCs → 20 defined drops; only the
        // first 16 losses keep a sample.
        let input = [ev(
            0,
            0,
            MidiKind::PerNoteControlChange {
                key: key(60),
                controller: PerNoteController {
                    space: MidiControllerSpace::Registered,
                    index: 1,
                },
                value: 1,
            },
        ); 20];
        let mut out = [MidiEvent::PLACEHOLDER; 4];
        let report = transcode_to_midi1(&input, None, &mut out);
        assert_eq!(report.input_count, 20);
        assert_eq!(report.output_count, 0);
        assert_eq!(report.fidelity, MidiFidelity::Unsupported);
        assert_eq!(report.losses_total, 20);
        assert_eq!(report.losses().count(), MIDI_CONVERSION_LOSS_CAPACITY);
        assert!(report.losses().all(|loss| matches!(
            loss,
            MidiConversionLoss::PerNoteToChannel { allocation: None }
        )));
    }
}
