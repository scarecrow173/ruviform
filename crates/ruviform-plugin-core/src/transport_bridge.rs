//! Transport span → plugin wire delivery bridge (Issue #190): maps the
//! canonical [`TransportSpan`]/[`ScheduledEvent`] contract from
//! `ruviform-media-core` onto the existing plugin wire types —
//! [`ProcessConfig`]'s `min_frames`/`max_frames`, per-call
//! [`TransportInfo`] and process-start-relative [`EventList`].
//!
//! This is the *thin* half of the contract: canonical identity, span
//! splitting, apply/receipt and budget logic live in media-core; here
//! lives only the wire conversion. One `process` call carries exactly
//! one transport context, so a logical span is cut into physical calls
//! by [`BlockContract::partition`] — never below `min_frames`, never
//! above `max_frames`.
//!
//! ## RT contract
//!
//! [`call_transport_info`], [`calls_for_span`] and
//! [`build_call_event_list`] are RT-suitable: pure integer math, no
//! allocation (the caller supplies the event scratch). No blocking or
//! I/O.

use ruviform_media_core::{
    EngineFrame, InBlockTransportSupport, MidiChannel, MidiController, MidiEvent, MidiGroup,
    MidiKind, NOTE_LEDGER_CAPACITY, NoteIdentity, Ppqn, ScheduledEvent, SpanContext, TempoMap,
    TransportPlan, TransportSpan, TransportStatus, event_engine_frame, event_generation_matches,
};

use crate::{Event, EventKind, EventList, ProcessConfig, TransportInfo};

/// Derives a [`BlockContract`] from an activated [`ProcessConfig`]. The
/// `in_block` capability is an adapter-attested input: `Unknown` and
/// `Declared` are never treated as supported — only
/// [`InBlockTransportSupport::Verified`] (proven end-to-end by an
/// adapter, e.g. CLAP `CLAP_EVENT_TRANSPORT`) may enable the in-block
/// transport-update path, which this `PoC` does not implement.
///
/// L0/L1 difference: an L0 gate rejects `frames < min_frames` inside the
/// lock, while L1 delegates `min_frames` to the child contract — the
/// caller passes the *effective* activated minimum here.
///
/// **RT contract:** non-RT — evaluated at activation/preflight.
#[must_use]
pub const fn contract_from_process_config(
    config: &ProcessConfig,
    in_block: InBlockTransportSupport,
) -> ruviform_media_core::BlockContract {
    ruviform_media_core::BlockContract::new(config.min_frames(), config.max_frames(), in_block)
}

/// The legal physical-call partition for `span` under `contract`, or
/// `None` when the span is undeliverable (no partition satisfies
/// `min_frames`/`max_frames`). Undeliverable spans must not reach a
/// plugin — the scheduler marks them `deliverable == false` and records
/// a fault.
///
/// **RT contract:** RT-suitable — pure integer math.
#[must_use]
pub fn calls_for_span(
    span: &TransportSpan,
    contract: &ruviform_media_core::BlockContract,
) -> Option<ruviform_media_core::CallPartition> {
    contract.partition(span.frames())
}

/// The [`TransportInfo`] snapshot for one physical call: status, the
/// transport position at the call's offset inside its span, the active
/// loop range, and — when the transport is playing and both a tempo map
/// and a requested `ppqn` are given — the musical-time snapshot via
/// [`TempoMap::media_to_beat`] + [`TempoMap::time_info`] (exact rational
/// path, no fixed-PPQN assumption). Stopped/paused snapshots carry their
/// media position but never invent or retain musical timing.
///
/// **RT contract:** RT-suitable — pure integer math.
#[must_use]
pub fn call_transport_info(
    ctx: &SpanContext,
    call_offset_frames: u32,
    tempo_map: Option<&TempoMap>,
    ppqn: Option<Ppqn>,
) -> TransportInfo {
    let position = ctx.position_at_offset(call_offset_frames);
    let mut info = TransportInfo::new(ctx.status, position);
    if let Some(range) = ctx.loop_range() {
        info = info.with_loop_range(range);
    }
    if ctx.status == TransportStatus::Playing
        && let (Some(map), Some(ppqn)) = (tempo_map, ppqn)
        && let Ok(beat) = map.media_to_beat(position)
    {
        info = info.with_exact_musical_position(beat);
        if let Ok(info_musical) = map.time_info(beat, ppqn) {
            info = info.with_musical(info_musical);
        }
    }
    info
}

/// Writes the events of `events` (a span's position-matched window —
/// see `ruviform_media_core::span_event_window`) whose engine frames
/// fall inside `[call_start, call_start + call_frames)` into `scratch`,
/// converted to *process-start-relative* `frame_offset`s, and validates
/// them as an [`EventList`].
///
/// The wire contract is preserved by construction: offsets are
/// nondecreasing (events are position-ordered), `frame_offset <
/// block_frames`, and a `call_frames == 0` flush call accepts offset 0
/// only.
///
/// Returns `None` when `scratch` is too small (a delivery budget
/// violation the caller should surface, not silently drop).
///
/// **RT contract:** RT-suitable — writes only into `scratch`, no
/// allocation.
#[must_use]
pub fn build_call_event_list<'a, P>(
    span: &TransportSpan,
    events: &[ScheduledEvent<P>],
    call_start: EngineFrame,
    call_frames: u32,
    scratch: &'a mut [Event],
    kind: impl Fn(&P) -> EventKind,
) -> Option<EventList<'a>> {
    let call_end = call_start.advance(u64::from(call_frames.max(1)));
    let mut n = 0usize;
    for ev in events {
        let Some(frame) = event_engine_frame(span, ev) else {
            continue;
        };
        if call_frames == 0 {
            if frame != call_start {
                continue;
            }
        } else if frame.checked_offset(call_start).is_none()
            || frame.checked_offset(call_end).is_some()
        {
            continue;
        }
        if n >= scratch.len() {
            return None;
        }
        let offset = u32::try_from(frame.checked_offset(call_start).unwrap_or(0)).unwrap_or(0);
        scratch[n] = Event::new(offset, kind(&ev.payload));
        n += 1;
    }
    EventList::new(&scratch[..n], call_frames).ok()
}

/// Observation counters for one [`chase_span_events`] scan — the
/// honesty surface for bounded-table loss and duplicate-pitch
/// normalization.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ChaseStats {
    /// Plan-prefix events examined (`position <=` the chase position),
    /// capped by [`CHASE_SCAN_BUDGET`].
    pub scanned: usize,
    /// Sounding note identities re-fired into `scratch`. Controller
    /// chase events are counted separately in [`Self::controller_chased`].
    pub chased: usize,
    /// Latest supported channel or per-key state events re-fired into
    /// `scratch`.
    pub controller_chased: usize,
    /// Note events that exceed fixed tracking capacity, or an ambiguous
    /// same-key re-attack under the damper which cannot be reconstructed.
    pub untracked: usize,
    /// State events that could not be tracked
    /// because the fixed controller-state table filled — they *may*
    /// include latest state at the position.
    pub controller_untracked: usize,
    /// Confirmed chase events that did not fit `scratch` — definitely
    /// not re-fired.
    pub truncated: usize,
    /// Excess overlapping note-ons normalized away by the
    /// discontinuity duplicate-pitch contract. One logical Note On per
    /// identity is still chased when that identity remains sounding.
    pub duplicate_pitch_collapsed: usize,
    /// The scan budget cut the prefix walk short: sounding state
    /// deeper than [`CHASE_SCAN_BUDGET`] events is unknown — some
    /// sounding notes or controller state may not be re-fired.
    pub incomplete: bool,
}

impl ChaseStats {
    /// Maximum plan-prefix events examined by one chase scan.
    pub const SCAN_BUDGET: usize = CHASE_SCAN_BUDGET;
    /// Maximum distinct Control Change / Pitch Bend state keys one
    /// chase scan can retain.
    pub const CONTROL_CAPACITY: usize = CHASE_CONTROL_CAPACITY;
    /// Fixed bridge output capacity. A damper-held voice can need a pair
    /// instead of a single attack; capacity loss is reported, never split.
    pub const EVENT_CAPACITY: usize = CHASE_EVENT_CAPACITY;
}

/// Maximum plan-prefix events examined by one [`chase_span_events`]
/// call. The scan walks *backward* from the chase position — nearest
/// events decide sounding state — so the bound keeps the RT cost
/// proportional to the budget, not the (unbounded) plan length.
pub const CHASE_SCAN_BUDGET: usize = 2048;

/// Maximum distinct Control Change / Pitch Bend state keys tracked by
/// one [`chase_span_events`] call. This is deliberately the same order
/// of bound as the note ledger: RT memory stays small and excess state
/// is defined loss surfaced through [`ChaseStats::controller_untracked`].
pub const CHASE_CONTROL_CAPACITY: usize = NOTE_LEDGER_CAPACITY;

/// Maximum events one full chase can emit when caller scratch is
/// sufficiently large for traditional key-down state: one event per controller-state slot plus one
/// per sounding note identity. A pedal-only voice needs an atomic on/off pair;
/// the same fixed output budget applies and insufficient space is reported.
pub const CHASE_EVENT_CAPACITY: usize = NOTE_LEDGER_CAPACITY + CHASE_CONTROL_CAPACITY;

/// A channel-state key reconstructed by chase. MIDI 1.0 traffic uses
/// group zero; the key still carries the canonical group so multi-group
/// events cannot collapse into each other.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ChaseControlKey {
    ControlChange {
        group: MidiGroup,
        channel: MidiChannel,
        controller: MidiController,
    },
    ChannelPressure(MidiGroup, MidiChannel),
    PolyPressure(NoteIdentity),
    Program(MidiGroup, MidiChannel),
    PitchBend {
        group: MidiGroup,
        channel: MidiChannel,
    },
}

/// Returns the reconstructable channel-state key for MIDI 1.0 channel
/// controller state. Poly pressure is subsequently scoped to its active attack.
fn chase_control_key(midi: MidiEvent) -> Option<ChaseControlKey> {
    match midi.kind {
        MidiKind::ControlChange { controller, .. } => Some(ChaseControlKey::ControlChange {
            group: midi.group,
            channel: midi.channel,
            controller,
        }),
        MidiKind::PitchBend { .. } => Some(ChaseControlKey::PitchBend {
            group: midi.group,
            channel: midi.channel,
        }),
        MidiKind::ProgramChange { .. } => Some(ChaseControlKey::Program(midi.group, midi.channel)),
        MidiKind::ChannelPressure { .. } => {
            Some(ChaseControlKey::ChannelPressure(midi.group, midi.channel))
        }
        MidiKind::PolyPressure { .. } => midi.ledger_key().map(ChaseControlKey::PolyPressure),
        _ => None,
    }
}

/// Per-key chase state tracked backward through the plan prefix.
/// `excess_offs` counts note-offs not yet paired with an earlier
/// note-on; `active_ons` counts note-ons no later off consumed — the
/// exact `NoteLedger` "ons minus offs" sounding semantics evaluated
/// in reverse. `latest_on_before_position` is the most recent note-on
/// strictly before the chase position, the single generated event a
/// chase may re-fire. The exact-position subsequence is tracked as an
/// independent ledger (`exact_active_ons`/`exact_excess_offs`) so its
/// source ordering can decide whether the ordinary event window already
/// leaves the identity sounding.
struct ChaseEntry {
    latest_on_before_position: Option<MidiEvent>,
    latest_on_depth: usize,
    first_off_after_last_attack: Option<(MidiEvent, usize)>,
    previous_off_depth: usize,
    exact_attack: bool,
    active_ons: u32,
    excess_offs: u32,
    exact_active_ons: u32,
    exact_excess_offs: u32,
}

type ChaseNoteTable = [Option<(NoteIdentity, ChaseEntry)>; NOTE_LEDGER_CAPACITY];
struct ChaseControlTable {
    slots: [Option<(ChaseControlKey, MidiEvent, i64, usize)>; CHASE_CONTROL_CAPACITY],
    // A bare PC cannot reconstruct the actual patch once bank state is involved.
    banked_channels: [u16; 16],
    // Reverse scan: oldest explicit Down in the final uninterrupted pedal-down
    // interval. Once a later Up is seen, no older Down can hold a voice now.
    pedal_floor: [[u16; 16]; 16],
    pedal_closed: [u16; 16],
}

impl ChaseControlTable {
    const fn new() -> Self {
        Self {
            slots: [None; CHASE_CONTROL_CAPACITY],
            banked_channels: [0; 16],
            pedal_floor: [[0; 16]; 16],
            pedal_closed: [0; 16],
        }
    }

    fn sounding_key_pressure(
        &self,
        identity: NoteIdentity,
        position_ticks: i64,
        on_depth: usize,
    ) -> Option<MidiEvent> {
        self.slots
            .iter()
            .flatten()
            .find_map(|(key, midi, ticks, depth)| {
                (*key == ChaseControlKey::PolyPressure(identity)
                    && *ticks < position_ticks
                    && *depth < on_depth)
                    .then_some(*midi)
            })
    }

    fn observe_controller(&mut self, midi: MidiEvent, depth: usize) {
        if let MidiKind::ControlChange { controller, value } = midi.kind
            && controller.get() == 64
        {
            let g = usize::from(midi.group.get());
            let channel = midi.channel.get();
            let bit = 1u16 << channel;
            if self.pedal_closed[g] & bit == 0 {
                if ruviform_media_core::MidiValue::as_u7(value) >= 64 {
                    self.pedal_floor[g][usize::from(channel)] =
                        u16::try_from(depth).unwrap_or(u16::MAX);
                } else {
                    self.pedal_closed[g] |= bit;
                }
            }
        }
        if matches!(
            midi.kind,
            MidiKind::BankedProgramChange { .. }
                | MidiKind::ControlChange {
                    controller: MidiController::BANK_MSB | MidiController::BANK_LSB,
                    ..
                }
        ) {
            self.banked_channels[usize::from(midi.group.get())] |= 1u16 << midi.channel.get();
        }
    }
}

/// Walks the generation-matching plan prefix backward and populates
/// the bounded reconstruction tables. The scan is the only unbounded
/// input in chase, so the budget check happens before every event.
fn scan_chase_prefix(
    plan: &TransportPlan<EventKind>,
    prefix_end: usize,
    ctx: &SpanContext,
    table: &mut ChaseNoteTable,
    control_table: &mut ChaseControlTable,
    stats: &mut ChaseStats,
) {
    // The events nearest the position dominate reconstruction state,
    // so a budgeted scan loses the least relevant history first.
    for ev in plan.events[..prefix_end].iter().rev() {
        if stats.scanned >= CHASE_SCAN_BUDGET {
            stats.incomplete = true;
            break;
        }
        stats.scanned += 1;
        if !event_generation_matches(ctx, ev) {
            continue;
        }
        let EventKind::Midi(midi) = ev.payload else {
            continue;
        };
        control_table.observe_controller(midi, stats.scanned);
        if let Some(control_key) = chase_control_key(midi) {
            let tracked = control_table.slots.iter_mut().find_map(|slot| {
                slot.as_mut()
                    .filter(|(key, ..)| *key == control_key)
                    .map(|(_, state, ..)| state)
            });
            if tracked.is_none() {
                let Some(slot) = control_table.slots.iter_mut().find(|slot| slot.is_none()) else {
                    // Table full — the newest state for this key cannot
                    // even be represented, so older events for it must
                    // not reconstruct a stale value. Defined loss.
                    stats.controller_untracked += 1;
                    continue;
                };
                *slot = Some((control_key, midi, ev.position_ticks(), stats.scanned));
            }
            continue;
        }
        let (Some(key), Some(on)) = (midi.ledger_key(), midi.effective_note_state()) else {
            continue;
        };
        let tracked = table
            .iter_mut()
            .find_map(|slot| slot.as_mut().filter(|(k, _)| *k == key).map(|(_, e)| e));
        let entry = if let Some(entry) = tracked {
            entry
        } else {
            let Some(slot) = table.iter_mut().find(|slot| slot.is_none()) else {
                // Table full — the key's sounding state is unknowable
                // within the bound; defined loss.
                stats.untracked += 1;
                continue;
            };
            *slot = Some((
                key,
                ChaseEntry {
                    latest_on_before_position: None,
                    latest_on_depth: 0,
                    first_off_after_last_attack: None,
                    previous_off_depth: 0,
                    exact_attack: false,
                    active_ons: 0,
                    excess_offs: 0,
                    exact_active_ons: 0,
                    exact_excess_offs: 0,
                },
            ));
            let Some((_, new_entry)) = slot else {
                continue;
            };
            new_entry
        };
        let at_position = ev.position_ticks() == ctx.position_ticks;
        if on {
            entry.exact_attack |= at_position;
            if !at_position && entry.latest_on_before_position.is_none() {
                entry.latest_on_before_position = Some(midi);
                entry.latest_on_depth = stats.scanned;
            }
            if at_position {
                if entry.exact_excess_offs > 0 {
                    entry.exact_excess_offs -= 1;
                } else {
                    entry.exact_active_ons = entry.exact_active_ons.saturating_add(1);
                }
            }
            if entry.excess_offs > 0 {
                entry.excess_offs -= 1;
            } else {
                entry.active_ons = entry.active_ons.saturating_add(1);
            }
        } else {
            if entry.latest_on_before_position.is_none() {
                // Reverse iteration overwrites repeated releases with the one
                // immediately following the original attack (the real key-up).
                entry.first_off_after_last_attack = Some((midi, stats.scanned));
            } else if entry.previous_off_depth == 0 {
                entry.previous_off_depth = stats.scanned;
            }
            if at_position {
                entry.exact_excess_offs = entry.exact_excess_offs.saturating_add(1);
            }
            entry.excess_offs = entry.excess_offs.saturating_add(1);
        }
    }
}

/// Emits controller state before note state, suppressing latest state
/// exactly at the chase position because the ordinary event window
/// owns that event.
fn emit_chase_events(
    ctx: &SpanContext,
    table: &ChaseNoteTable,
    control_table: &ChaseControlTable,
    scratch: &mut [Event],
    stats: &mut ChaseStats,
) -> usize {
    let mut n = 0usize;
    for slot in control_table.slots.iter().flatten() {
        let (key, midi_state, state_ticks, _) = slot;
        if matches!(key, ChaseControlKey::PolyPressure(_)) || *state_ticks >= ctx.position_ticks {
            continue;
        }
        if let ChaseControlKey::Program(group, channel) = key
            && (stats.incomplete
                || control_table.banked_channels[usize::from(group.get())]
                    & (1u16 << channel.get())
                    != 0)
        {
            stats.controller_untracked += 1;
            continue;
        }
        if n < scratch.len() {
            scratch[n] = Event::new(0, EventKind::Midi(*midi_state));
            n += 1;
            stats.controller_chased += 1;
        } else {
            stats.truncated += 1;
        }
    }
    for slot in table.iter().flatten() {
        let (identity, entry) = slot;
        // Exact-position attacks are delivered unchanged by the ordinary
        // plan window, so they are never part of collapse accounting. Count only
        // pre-position active attacks the reconstruction suppresses:
        // when an exact active subsequence owns the logical attack every
        // surviving pre-position attack is lost; otherwise one generated
        // chase represents the first and only the excess is lost.
        let pre_position_active_ons = entry.active_ons.saturating_sub(entry.exact_active_ons);
        let collapsed = if entry.exact_active_ons > 0 {
            pre_position_active_ons
        } else {
            pre_position_active_ons.saturating_sub(1)
        };
        stats.duplicate_pitch_collapsed += usize::try_from(collapsed).unwrap_or(usize::MAX);
        // Exact-position note events are delivered by the ordinary
        // window. When that exact subsequence itself ends active (an
        // exact `On`, including `Off → On`), it already owns the one
        // logical re-fire and chase must not duplicate it. When it
        // does not (`On → Off` dead-note ordering, or offs alone), a
        // still-sounding pre-position note still needs its own re-fire.
        let Some(last_on) = entry.latest_on_before_position else {
            continue;
        };
        let floor = usize::from(
            control_table.pedal_floor[usize::from(identity.group.get())]
                [usize::from(identity.channel.get())],
        );
        if entry.previous_off_depth != 0 && entry.previous_off_depth < floor {
            // A second attack on the same pitch while the old one is still
            // sustained has no MIDI 1 voice identity. Report the ambiguity.
            stats.untracked += 1;
            continue;
        }
        // Expression belongs to this attack, not an earlier voice of the
        // same pitch. A pedal-held note is still sounding after its key-up.
        let pressure = control_table.sounding_key_pressure(
            *identity,
            ctx.position_ticks,
            entry.latest_on_depth,
        );
        if entry.active_ons == 0 {
            if !entry.exact_attack
                && let Some((off, depth)) = entry.first_off_after_last_attack
                && depth < floor
                && depth < entry.latest_on_depth
            {
                // Without the retained pedal value, a synthetic on/off would
                // be a click, not a held voice. Never emit a partial pair.
                let have_pedal = control_table.slots.iter().flatten().any(|(_,midi,..)|
                    midi.group == identity.group && midi.channel == identity.channel &&
                    matches!(midi.kind, MidiKind::ControlChange{controller,..} if controller.get()==64));
                let needed = 2 + usize::from(pressure.is_some());
                if have_pedal && scratch.len() - n >= needed {
                    scratch[n] = Event::new(0, EventKind::Midi(last_on));
                    n += 1;
                    if let Some(midi) = pressure {
                        scratch[n] = Event::new(0, EventKind::Midi(midi));
                        n += 1;
                        stats.controller_chased += 1;
                    }
                    scratch[n] = Event::new(0, EventKind::Midi(off));
                    n += 1;
                    stats.chased += 1;
                } else {
                    stats.truncated += needed;
                }
            }
            continue;
        }
        if entry.exact_active_ons > 0 {
            continue;
        }
        if n < scratch.len() {
            scratch[n] = Event::new(0, EventKind::Midi(last_on));
            n += 1;
            stats.chased += 1;
        } else {
            stats.truncated += 1;
        }
        if let Some(midi) = pressure {
            if n < scratch.len() {
                scratch[n] = Event::new(0, EventKind::Midi(midi));
                n += 1;
                stats.controller_chased += 1;
            } else {
                stats.truncated += 1;
            }
        }
    }
    n
}

/// Reconstructs MIDI channel state at `ctx.position_ticks` from the
/// plan prefix and writes the chase set into `scratch`: first the
/// latest MIDI 1.0 channel Control Change / Pitch Bend state, then at
/// most one `NoteOn` for every key still sounding, all at offset 0.
///
/// "Still sounding" follows `NoteLedger` semantics over plan events at
/// `position <= ctx.position_ticks` whose generation tags match `ctx`
/// ([`event_generation_matches`]): effective note-ons (including
/// re-triggers, which bump the count) minus note-offs. A controller
/// event whose latest state sits *at* the span position is not chased —
/// the normal event window already delivers it at offset 0. When
/// combining the two streams, [`crate::merge_call_events_with_pitch_chase`]
/// lets a generated note attack read the same-frame plan's bend without
/// duplicating or rearranging the authored plan events.
///
/// A plan owner needing defined pitch *before* its first automation
/// event can author an initial MIDI Pitch Bend with
/// [`ruviform_media_core::TransportPlanBuilder::event`] at the plan's
/// declared start, before the first note on that group/channel. The
/// initial value is ordinary generation-bound history and is chased
/// at later in-range seeks within the same budgets. A plan without such
/// history does not send a synthetic center or borrow a retired
/// plan's value. Stop releases notes; it does not initialize pitch.
///
/// Exact-position notes need ordering-aware treatment because note-ons
/// are attacks, not idempotent controller state. The exact-position
/// subsequence for an identity is evaluated as its own ledger in
/// authored order:
///
/// - when that subsequence itself ends active (`On`, or `Off → On`),
///   the ordinary event window already leaves one logical attack
///   sounding, so chase emits no duplicate Note On;
/// - when it does not (`On → Off` dead-note ordering, or Note Offs
///   alone) but the whole-prefix state is still sounding, chase emits
///   the latest Note On strictly before the position. The ordinary
///   exact-position events retain authored order; the cross-source
///   Note-Off constraint moves the generated re-fire after those
///   note-offs so a dead pair cannot silence the survivor.
///
/// Chased events are `Event::new(0, EventKind::Midi(..))` emitted in
/// fixed-category order (controller state before notes) and in
/// backward-scan discovery order inside each category, deterministic
/// for a given plan and position.
///
/// ## Duplicate-pitch contract
///
/// MIDI 1.0 cannot identify which overlapping Note On a later Note Off
/// retires. Ruviform therefore treats discontinuity reconstruction as
/// **defined loss normalization**, not multiplicity re-fire and not a
/// silent boolean collapse: reconstruction represents a still-sounding
/// identity by at most one logical Note On after the discontinuity.
/// [`ChaseStats::duplicate_pitch_collapsed`] counts only the active
/// overlapping Note Ons strictly before the position that this
/// reconstruction suppresses — the excess when one generated chase is
/// emitted, or every surviving pre-position attack when an active-ending
/// exact-position subsequence owns the ordinary wire re-fire. Note
/// attacks exactly at the position are ordinary authored plan events:
/// they are delivered unchanged by the plan window, never rewritten by
/// chase, and never counted as reconstruction collapse. The bridge's
/// generated `release_all` teardown is likewise one synthetic Note Off
/// per identity, and merge ordering keeps that release before the
/// re-fired attack. This is the only contract that matches the bounded
/// wire representation without inventing voice identity the protocol
/// does not carry.
///
/// Channel pressure is channel-wide; poly pressure is reconstructed after the
/// sounding key, only when authored during its current attack. Standalone Program Change
/// is replayed only with complete history and no bank selection on that channel.
/// A released key sustained by CC64 is reconstructed as a note-on/key-up pair
/// under the restored pedal. Incomplete scans or capacity loss remain observable.
/// MIDI 2.0 per-note controllers, registered controllers and banked program changes are outside the
/// contract. An empty list is returned when `ctx.status` is not
/// `Playing`.
///
/// When the bounded [`NOTE_LEDGER_CAPACITY`] note table fills, further
/// note events for unseen keys are skipped and counted in
/// [`ChaseStats::untracked`]. When the bounded
/// [`CHASE_CONTROL_CAPACITY`] controller table fills, further control
/// events for unseen state keys are counted in
/// [`ChaseStats::controller_untracked`]. When the prefix exceeds
/// [`CHASE_SCAN_BUDGET`], the walk stops and sets
/// [`ChaseStats::incomplete`] — all are defined loss, surfaced through
/// the stats for the caller to report.
///
/// **RT contract:** RT-suitable — bounded `O(min(prefix,
/// CHASE_SCAN_BUDGET) · (NOTE_LEDGER_CAPACITY + CHASE_CONTROL_CAPACITY))`
/// scan, writes only into `scratch`, no allocation.
pub fn chase_span_events<'a>(
    plan: &TransportPlan<EventKind>,
    ctx: &SpanContext,
    scratch: &'a mut [Event],
) -> (&'a mut [Event], ChaseStats) {
    let mut stats = ChaseStats::default();
    if ctx.status != TransportStatus::Playing {
        return (&mut scratch[..0], stats);
    }
    let prefix_end = plan
        .events
        .partition_point(|e| e.position_ticks() <= ctx.position_ticks);
    let mut table: ChaseNoteTable = [const { None }; NOTE_LEDGER_CAPACITY];
    let mut control_table = ChaseControlTable::new();
    scan_chase_prefix(
        plan,
        prefix_end,
        ctx,
        &mut table,
        &mut control_table,
        &mut stats,
    );
    let n = emit_chase_events(ctx, &table, &control_table, scratch, &mut stats);
    (&mut scratch[..n], stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ParamEvent;
    use crate::param::{ParamId, ParamValue};
    use ruviform_media_core::{
        ClockEpochId, EngineFrame, LoopOccurrence, MediaTime, PlanGeneration, SpanContext,
        TempoMapRevision, TimeBase, TransportGeneration, TransportStatus,
    };

    fn base() -> TimeBase {
        TimeBase::sample_rate(48_000).unwrap()
    }

    #[allow(clippy::trivially_copy_pass_by_ref)] // signature fixed by fn(&T)
    fn kind(p: &u32) -> EventKind {
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(*p),
            value: ParamValue::new(1.0).unwrap(),
        })
    }

    fn scratch() -> [Event; 8] {
        [Event::new(0, kind(&0)); 8]
    }

    fn ctx(pos: i64) -> SpanContext {
        SpanContext {
            status: TransportStatus::Playing,
            position_ticks: pos,
            position_base: base(),
            loop_ticks: None,
            occurrence: LoopOccurrence::new(0),
            clock_epoch: ClockEpochId::new(0),
            transport_generation: TransportGeneration::new(0),
            plan_generation: PlanGeneration::new(1),
            tempo_revision: TempoMapRevision::new(0),
        }
    }

    fn span(start: u64, end: u64, pos: i64) -> TransportSpan {
        TransportSpan {
            start: EngineFrame::new(ClockEpochId::new(0), start),
            end: EngineFrame::new(ClockEpochId::new(0), end),
            ctx: ctx(pos),
            deliverable: true,
        }
    }

    /// Builds events through the real plan builder (position → ticks
    /// conversion + generation stamping are its job).
    fn plan_of(entries: &[(i64, u64, u32)]) -> TransportPlan<u32> {
        let mut b = ruviform_media_core::TransportPlanBuilder::new(base(), PlanGeneration::new(1));
        for &(pos, seq, p) in entries {
            b.event(MediaTime::new(pos, base()), seq, p).unwrap();
        }
        b.build()
    }

    // ------------------------------------------------------------------
    // chase_span_events
    // ------------------------------------------------------------------

    use ruviform_media_core::{
        MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, MidiProgram, MidiValue,
        NoteKey,
    };

    fn on(key: u8) -> EventKind {
        on_at(0, 0, key)
    }

    fn on_velocity(key: u8, velocity: u8) -> EventKind {
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(key).unwrap(),
                velocity: MidiValue::from_u7(velocity),
            },
        })
    }

    fn on_at(group: u8, channel: u8, key: u8) -> EventKind {
        EventKind::Midi(MidiEvent {
            group: MidiGroup::new(group).unwrap(),
            channel: MidiChannel::new(channel).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(key).unwrap(),
                velocity: MidiValue::from_u7(100),
            },
        })
    }

    fn off(key: u8) -> EventKind {
        off_at(0, 0, key)
    }

    fn off_at(group: u8, channel: u8, key: u8) -> EventKind {
        EventKind::Midi(MidiEvent {
            group: MidiGroup::new(group).unwrap(),
            channel: MidiChannel::new(channel).unwrap(),
            kind: MidiKind::NoteOff {
                key: NoteKey::new(key).unwrap(),
                velocity: 0,
            },
        })
    }

    fn cc(controller: u8, value: u8) -> EventKind {
        cc_at(0, 0, controller, value)
    }

    fn cc_at(group: u8, channel: u8, controller: u8, value: u8) -> EventKind {
        EventKind::Midi(MidiEvent {
            group: MidiGroup::new(group).unwrap(),
            channel: MidiChannel::new(channel).unwrap(),
            kind: MidiKind::ControlChange {
                controller: MidiController::new(controller).unwrap(),
                value: MidiValue::from_u7(value),
            },
        })
    }

    fn bend(value: i32) -> EventKind {
        midi0(MidiKind::PitchBend { value })
    }

    fn midi0(kind: MidiKind) -> EventKind {
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind,
        })
    }

    fn midi_plan_of(entries: &[(i64, u64, EventKind)]) -> TransportPlan<EventKind> {
        let mut b = ruviform_media_core::TransportPlanBuilder::new(base(), PlanGeneration::new(1));
        for (pos, seq, k) in entries {
            b.event(MediaTime::new(*pos, base()), *seq, *k).unwrap();
        }
        b.build()
    }

    fn chased_keys(chased: &[Event]) -> Vec<u8> {
        chased
            .iter()
            .filter_map(|e| match e.kind() {
                EventKind::Midi(m) => match m.kind {
                    MidiKind::NoteOn { key, .. } => Some(key.get()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Observed {
        Cc(u8, u8),
        Bend(i32),
        On(u8, u8),
    }

    fn observed(chased: &[Event]) -> Vec<Observed> {
        chased
            .iter()
            .filter_map(|e| match e.kind() {
                EventKind::Midi(m) => match m.kind {
                    MidiKind::ControlChange { controller, value } => {
                        Some(Observed::Cc(controller.get(), MidiValue::as_u7(value)))
                    }
                    MidiKind::PitchBend { value } => Some(Observed::Bend(value)),
                    MidiKind::NoteOn { key, velocity } => {
                        Some(Observed::On(key.get(), MidiValue::as_u7(velocity)))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn chase_refires_only_still_sounding_keys() {
        // key 60: on@0 off@100 → sounding across pos 50 only.
        // key 64: on@20, never off → sounding at 80.
        let plan = midi_plan_of(&[(0, 0, on(60)), (20, 1, on(64)), (100, 2, off(60))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(80), &mut scratch);
        // Backward scan emits nearest-position keys first — deterministic
        // for a given plan and position.
        assert_eq!(chased_keys(chased), vec![64, 60]);
        assert_eq!(stats.scanned, 2);
        assert_eq!(stats.chased, 2);
        assert!(chased.iter().all(|e| e.frame_offset() == 0));
    }

    #[test]
    fn chase_skips_completed_notes_and_uses_latest_retrigger() {
        let plan = midi_plan_of(&[(0, 0, on(60)), (50, 1, off(60)), (60, 2, on(61))]);
        let mut scratch = scratch();
        let (chased, _) = chase_span_events(&plan, &ctx(80), &mut scratch);
        assert_eq!(chased_keys(chased), vec![61]);
    }

    #[test]
    fn chase_excludes_on_at_exact_position() {
        // The NoteOn at pos == position is delivered by the normal
        // span window — chasing it too would double-fire.
        let plan = midi_plan_of(&[(50, 0, on(60))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(chased, []);
        assert_eq!(stats.chased, 0);
    }

    #[test]
    fn chase_counts_exact_position_duplicate_collapse() {
        // The exact-position attack owns the wire re-fire, so no chase
        // event is emitted — but the older overlapping attack is still
        // normalized away and must remain observable.
        let plan = midi_plan_of(&[(0, 0, on(60)), (50, 1, on(60))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(chased, []);
        assert_eq!(stats.chased, 0);
        assert_eq!(stats.duplicate_pitch_collapsed, 1);
    }

    #[test]
    fn chase_does_not_count_ordinary_exact_position_ons_as_collapsed() {
        // Two attacks exactly at the position are both delivered by the
        // ordinary plan window. Chase neither emits nor normalizes them,
        // so reporting a collapse would be false observability.
        let plan = midi_plan_of(&[(50, 1, on_velocity(60, 80)), (50, 2, on_velocity(60, 90))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(chased, []);
        assert_eq!(stats.chased, 0);
        assert_eq!(stats.duplicate_pitch_collapsed, 0);
    }

    #[test]
    fn chase_exact_position_dead_note_does_not_silence_sustained_note() {
        // The exact On→Off pair is an authored dead note owned by the
        // ordinary window. It must not suppress the older sustained
        // note: chase re-fires that older attack before the pair, so
        // the pair's off retires only one overlapping logical note.
        let plan = midi_plan_of(&[
            (0, 0, on_velocity(60, 100)),
            (50, 1, on_velocity(60, 80)),
            (50, 2, off(60)),
        ]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(observed(chased), vec![Observed::On(60, 100)]);
        assert_eq!(stats.chased, 1);
    }

    #[test]
    fn chase_exact_position_off_then_on_is_owned_by_window() {
        // The exact Off→On sequence itself ends active, so the ordinary
        // window already represents the one logical post-seek note.
        let plan = midi_plan_of(&[(0, 0, on(60)), (50, 1, off(60)), (50, 2, on(60))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(chased, []);
        assert_eq!(stats.chased, 0);
    }

    #[test]
    fn chase_exact_position_off_does_not_drop_surviving_duplicate_note() {
        // Two pre-position attacks minus one exact off leave one
        // sounding note. The exact off itself cannot represent that
        // survivor, so chase re-fires the latest pre-position attack;
        // merge ordering places the cross-source off before it.
        let plan = midi_plan_of(&[
            (0, 0, on_velocity(60, 100)),
            (10, 1, on_velocity(60, 90)),
            (50, 2, off(60)),
        ]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(observed(chased), vec![Observed::On(60, 90)]);
        assert_eq!(stats.chased, 1);
        assert_eq!(stats.duplicate_pitch_collapsed, 0);
    }

    #[test]
    fn chase_matches_forward_ledger_for_all_short_note_sequences() {
        // A leading sentinel bit encodes length; 1 is the empty sequence.
        // Walk forwards without sharing the production reverse scan.
        let mut totals = (0, 0, 0);
        let mut scratch = scratch();
        for before in 1_u32..128 {
            for exact in 1_u32..128 {
                let mut entries = Vec::new();
                let mut pre = 0_usize;
                let mut at = 0_usize;
                let mut latest = None;
                for (word, is_exact) in [(before, false), (exact, true)] {
                    for bit in 0..word.ilog2() {
                        let seq = u8::try_from(entries.len()).unwrap();
                        let event = if word & (1 << bit) != 0 {
                            let attack = on_velocity(60, 32 + seq);
                            if is_exact {
                                at += 1;
                            } else {
                                pre += 1;
                                latest = Some(attack);
                            }
                            attack
                        } else {
                            if is_exact && at > 0 {
                                at -= 1;
                            } else {
                                pre = pre.saturating_sub(1);
                            }
                            off(60)
                        };
                        let pos = if is_exact { 8 } else { i64::from(bit) };
                        entries.push((pos, u64::from(seq), event));
                    }
                }
                let plan = midi_plan_of(&entries);
                let (chased, stats) = chase_span_events(&plan, &ctx(8), &mut scratch);
                let expected = usize::from(pre > 0 && at == 0);
                assert_eq!(chased.len(), expected, "before={before:b}, exact={exact:b}");
                if expected != 0 {
                    assert_eq!(chased[0], Event::new(0, latest.unwrap()));
                }
                assert_eq!(
                    stats,
                    ChaseStats {
                        scanned: entries.len(),
                        chased: expected,
                        duplicate_pitch_collapsed: pre - expected,
                        ..ChaseStats::default()
                    }
                );
                totals.0 += 1;
                totals.1 += stats.chased;
                totals.2 += stats.duplicate_pitch_collapsed;
            }
        }
        assert_eq!(totals, (16_129, 1_542, 10_166));
    }

    #[test]
    fn chase_exact_controller_suppression_is_group_and_generation_local() {
        let other_group = cc_at(1, 0, 7, 30);
        let sustained = on_velocity(60, 48);
        let plan = midi_plan_of(&[
            (0, 0, cc(7, 70)),
            (1, 1, other_group),
            (2, 2, bend(3)),
            (3, 3, sustained),
            (8, 4, cc(7, 84)),
            (8, 5, bend(-4)),
            (9, 6, off(60)),
        ]);
        let mut scratch = scratch();
        let (events, stats) = chase_span_events(&plan, &ctx(8), &mut scratch);
        assert_eq!(
            events,
            [Event::new(0, other_group), Event::new(0, sustained)]
        );
        assert_eq!(
            stats,
            ChaseStats {
                scanned: 6,
                chased: 1,
                controller_chased: 1,
                ..ChaseStats::default()
            }
        );
        let stale = SpanContext {
            plan_generation: PlanGeneration::new(2),
            ..ctx(8)
        };
        let (events, stats) = chase_span_events(&plan, &stale, &mut scratch);
        assert_eq!(events, []);
        assert_eq!(
            stats,
            ChaseStats {
                scanned: 6,
                ..ChaseStats::default()
            }
        );
    }

    #[test]
    fn chase_reconstructs_latest_cc_and_pitch_bend_before_notes() {
        let plan = midi_plan_of(&[
            (0, 0, on(60)),
            (10, 1, cc(1, 10)),
            (20, 2, bend(-100)),
            (30, 3, cc(1, 20)),
            (40, 4, cc(7, 90)),
            (50, 5, bend(200)),
        ]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(80), &mut scratch);
        assert_eq!(
            observed(chased),
            vec![
                Observed::Bend(200),
                Observed::Cc(7, 90),
                Observed::Cc(1, 20),
                Observed::On(60, 100),
            ],
            "controller chase precedes note chase in backward-scan discovery order"
        );
        assert_eq!(stats.controller_chased, 3);
        assert_eq!(stats.chased, 1);
        assert!(chased.iter().all(|e| e.frame_offset() == 0));
    }

    #[test]
    fn chase_separates_controller_state_by_channel_and_group() {
        let plan = midi_plan_of(&[
            (0, 0, cc_at(0, 0, 1, 10)),
            (10, 1, cc_at(0, 1, 1, 20)),
            (20, 2, cc_at(1, 0, 1, 30)),
        ]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(80), &mut scratch);
        assert_eq!(
            observed(chased),
            vec![
                Observed::Cc(1, 30),
                Observed::Cc(1, 20),
                Observed::Cc(1, 10),
            ]
        );
        assert_eq!(stats.controller_chased, 3);
    }

    #[test]
    fn chase_excludes_controller_state_at_exact_position() {
        // The exact-position CC and bend are delivered by the normal
        // event window, so neither they nor the older values they
        // supersede may be chased.
        let plan = midi_plan_of(&[
            (10, 0, cc(1, 10)),
            (20, 1, bend(-100)),
            (50, 2, cc(1, 90)),
            (50, 3, bend(300)),
        ]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch);
        assert_eq!(chased, []);
        assert_eq!(stats.controller_chased, 0);
    }

    #[test]
    fn chase_pressure_is_scoped_to_the_sounding_attack_and_exact_value() {
        let key = NoteKey::new(60).unwrap();
        let pressure = |v| {
            midi0(MidiKind::PolyPressure {
                key,
                pressure: MidiValue::from_u7(v),
            })
        };
        let channel = |v| {
            midi0(MidiKind::ChannelPressure {
                pressure: MidiValue::from_u7(v),
            })
        };
        let plan = midi_plan_of(&[
            (1, 0, channel(0)),
            (3, 2, on(60)),
            (4, 3, pressure(127)),
            (6, 4, off(60)),
            (8, 5, on(60)),
            (10, 6, pressure(12)),
            (10, 7, pressure(0)),
        ]);
        for (pos, want) in [
            (0, vec![]),
            (5, vec![channel(0), on(60), pressure(127)]),
            (7, vec![channel(0)]),
            (9, vec![channel(0), on(60)]),
            (10, vec![channel(0), on(60)]),
            (11, vec![channel(0), on(60), pressure(0)]),
        ] {
            let mut out = scratch();
            let (events, _) = chase_span_events(&plan, &ctx(pos), &mut out);
            assert_eq!(
                events.iter().copied().map(Event::kind).collect::<Vec<_>>(),
                want,
                "frame {pos}"
            );
        }
    }

    #[test]
    fn chase_program_never_invents_zero_or_treats_banked_history_as_a_plain_patch() {
        let pc = |value| {
            midi0(MidiKind::ProgramChange {
                program: MidiProgram::new(value).unwrap(),
            })
        };
        let bank_other = EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(1).unwrap(),
            kind: MidiKind::ControlChange {
                controller: MidiController::BANK_MSB,
                value: 0,
            },
        });
        let plan = midi_plan_of(&[
            (2, 0, pc(127)),
            (3, 1, pc(0)),
            (4, 2, bank_other),
            (6, 3, cc(32, 1)),
            (8, 4, pc(7)),
        ]);
        for (pos, want, lost) in [
            (1, None, 0),
            (2, None, 0),
            (4, Some(pc(0)), 0),
            (5, Some(pc(0)), 0),
            (7, None, 1),
            (9, None, 1),
        ] {
            let mut out = scratch();
            let (events, stats) = chase_span_events(&plan, &ctx(pos), &mut out);
            let pcs: Vec<_> = events
                .iter()
                .copied()
                .map(Event::kind)
                .filter(|e| {
                    matches!(
                        e,
                        EventKind::Midi(MidiEvent {
                            kind: MidiKind::ProgramChange { .. },
                            ..
                        })
                    )
                })
                .collect();
            assert_eq!(pcs, want.into_iter().collect::<Vec<_>>(), "frame {pos}");
            assert_eq!(stats.controller_untracked, lost);
        }
    }

    #[test]
    fn pedal_chase_reconstructs_a_released_key_only_inside_its_authored_down_interval() {
        let entries = [
            (10, 0, on(60)),
            (20, 1, cc(64, 127)),
            (30, 2, off(60)),
            (60, 3, cc(64, 0)),
        ];
        let plan = midi_plan_of(&entries);
        for (pos, want) in [
            (40, vec![cc(64, 127), on(60), off(60)]),
            (60, vec![]),
            (61, vec![cc(64, 0)]),
        ] {
            let mut out = scratch();
            let (events, stats) = chase_span_events(&plan, &ctx(pos), &mut out);
            assert_eq!(
                events.iter().copied().map(Event::kind).collect::<Vec<_>>(),
                want,
                "frame {pos}"
            );
            assert_eq!(stats.truncated + stats.untracked, 0);
        }
        let mut out = scratch();
        let (events, stats) = chase_span_events(&plan, &ctx(40), &mut out[..2]);
        assert_eq!(
            events.len(),
            1,
            "no orphan attack when the paired key-up cannot fit"
        );
        assert_eq!(stats.truncated, 2);
    }

    #[test]
    fn damper_retrigger_reports_ambiguous_identity_without_guessing_a_voice() {
        let plan = midi_plan_of(&[
            (10, 0, on(60)),
            (20, 1, cc(64, 127)),
            (30, 2, off(60)),
            (35, 3, on(60)),
        ]);
        let mut out = scratch();
        let (events, stats) = chase_span_events(&plan, &ctx(40), &mut out);
        assert_eq!(
            events.iter().copied().map(Event::kind).collect::<Vec<_>>(),
            [cc(64, 127)]
        );
        assert_eq!(stats.untracked, 1);
        assert_eq!(stats.chased, 0);
    }

    #[test]
    fn pedal_chase_does_not_pair_a_stray_release_with_a_pre_pedal_note() {
        let plan = midi_plan_of(&[
            (1, 0, on(60)),
            (2, 1, off(60)),
            (3, 2, cc(64, 64)),
            (4, 3, off(60)),
        ]);
        let mut out = scratch();
        let (events, _) = chase_span_events(&plan, &ctx(8), &mut out);
        assert_eq!(
            events.iter().copied().map(Event::kind).collect::<Vec<_>>(),
            [cc(64, 64)]
        );
    }

    #[test]
    fn chase_duplicate_pitch_refires_latest_once_and_counts_defined_loss() {
        let plan = midi_plan_of(&[(0, 0, on_velocity(60, 100)), (10, 1, on_velocity(60, 90))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(20), &mut scratch);
        assert_eq!(observed(chased), vec![Observed::On(60, 90)]);
        assert_eq!(stats.chased, 1);
        assert_eq!(stats.duplicate_pitch_collapsed, 1);
    }

    #[test]
    fn chase_duplicate_pitch_paired_off_leaves_single_active_on() {
        let plan = midi_plan_of(&[
            (0, 0, on_velocity(60, 100)),
            (10, 1, on_velocity(60, 90)),
            (20, 2, off(60)),
        ]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(30), &mut scratch);
        assert_eq!(observed(chased), vec![Observed::On(60, 90)]);
        assert_eq!(stats.chased, 1);
        assert_eq!(stats.duplicate_pitch_collapsed, 0);
    }

    #[test]
    fn chase_reports_controller_table_overflow() {
        let mut entries = Vec::new();
        for i in 0..=CHASE_CONTROL_CAPACITY {
            let channel = u8::try_from(i / 128).unwrap();
            let controller = u8::try_from(i % 128).unwrap();
            let pos = i64::try_from(i).unwrap();
            entries.push((
                pos,
                u64::try_from(i).unwrap(),
                cc_at(0, channel, controller, 7),
            ));
        }
        let plan = midi_plan_of(&entries);
        let mut scratch = vec![Event::new(0, kind(&0)); CHASE_EVENT_CAPACITY];
        let (chased, stats) = chase_span_events(&plan, &ctx(10_000), &mut scratch);
        assert_eq!(stats.controller_chased, CHASE_CONTROL_CAPACITY);
        assert_eq!(stats.controller_untracked, 1);
        assert_eq!(chased.len(), CHASE_CONTROL_CAPACITY);
    }

    #[test]
    fn chase_empty_when_not_playing() {
        let plan = midi_plan_of(&[(0, 0, on(60))]);
        let mut c = ctx(80);
        c.status = TransportStatus::Paused;
        let mut scratch = scratch();
        let (chased, _) = chase_span_events(&plan, &c, &mut scratch);
        assert_eq!(chased, []);
    }

    #[test]
    fn chase_ignores_stale_plan_generation() {
        let mut plan = midi_plan_of(&[(0, 0, on(60))]);
        plan.events[0].plan_generation = PlanGeneration::new(99);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(80), &mut scratch);
        assert_eq!(chased, []);
        assert_eq!(stats.scanned, 1);
        assert_eq!(stats.chased, 0);
    }

    #[test]
    fn chase_reports_scratch_truncation() {
        let plan = midi_plan_of(&[(0, 0, on(60)), (10, 1, on(64))]);
        let mut scratch = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(80), &mut scratch[..1]);
        assert_eq!(chased.len(), 1);
        assert_eq!(stats.truncated, 1);
    }

    #[test]
    fn chase_respects_scan_budget() {
        // Prefix longer than CHASE_SCAN_BUDGET — the backward walk
        // stops at the bound, flags the loss, and still chases the
        // keys nearest the position.
        let mut entries = Vec::with_capacity(CHASE_SCAN_BUDGET + 128);
        for i in 0..(CHASE_SCAN_BUDGET + 128) {
            let pos = i64::try_from(i).unwrap();
            entries.push((
                pos,
                u64::try_from(i).unwrap(),
                on(60 + u8::try_from(i % 4).unwrap()),
            ));
        }
        let plan = midi_plan_of(&entries);
        let mut scratch: [Event; NOTE_LEDGER_CAPACITY] =
            [Event::new(0, kind(&0)); NOTE_LEDGER_CAPACITY];
        let (chased, stats) = chase_span_events(&plan, &ctx(99_000), &mut scratch);
        assert_eq!(stats.scanned, CHASE_SCAN_BUDGET);
        assert!(stats.incomplete);
        // The four keys' latest ons are all within the scanned tail.
        assert_eq!(stats.chased, 4);
        assert_eq!(chased.len(), 4);
    }

    /// Issue #317 (c)/D9: chase state keys on the full
    /// [`NoteIdentity`] — the same key on two groups is two
    /// independent sounding notes, and an off only retires the
    /// identity it addresses.
    #[test]
    fn chase_tracks_identities_independently() {
        // g0k60 and g1k60 both on; the g1 off retires only g1.
        let plan = midi_plan_of(&[
            (0, 0, on_at(0, 0, 60)),
            (10, 1, on_at(1, 0, 60)),
            (20, 2, off_at(1, 0, 60)),
        ]);
        let mut scratch_a = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch_a);
        assert_eq!(stats.chased, 1);
        assert_eq!(chased.len(), 1);
        assert!(matches!(
            chased[0].kind(),
            EventKind::Midi(m)
                if m.group == MidiGroup::ZERO
                    && matches!(m.kind, MidiKind::NoteOn { key, .. } if key == NoteKey::new(60).unwrap())
        ));

        // Without the g1 off both identities are re-fired.
        let plan = midi_plan_of(&[(0, 0, on_at(0, 0, 60)), (10, 1, on_at(1, 0, 60))]);
        let mut scratch_b = scratch();
        let (chased, stats) = chase_span_events(&plan, &ctx(50), &mut scratch_b);
        assert_eq!(stats.chased, 2);
        let mut groups: Vec<u8> = chased
            .iter()
            .filter_map(|e| match e.kind() {
                EventKind::Midi(m) => Some(m.group.get()),
                _ => None,
            })
            .collect();
        groups.sort_unstable();
        assert_eq!(groups, [0, 1]);
    }

    /// RT contract: the chase scan is bounded and allocation-free.
    #[test]
    fn rt_chase_span_events_no_alloc() {
        let plan = midi_plan_of(&[
            (0, 0, on(60)),
            (10, 1, on_at(1, 0, 64)),
            (20, 2, off(60)),
            (30, 3, cc(1, 64)),
            (40, 4, bend(200)),
        ]);
        let mut scratch = scratch();
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let (chased, stats) = chase_span_events(&plan, &ctx(80), &mut scratch);
            core::hint::black_box((chased, stats))
        });
    }

    #[test]
    fn contract_maps_process_config() {
        let config = ProcessConfig::new(
            ruviform_audio_core::SampleRate::new(48_000).unwrap(),
            128,
            512,
        )
        .unwrap();
        let c = contract_from_process_config(&config, InBlockTransportSupport::Unknown);
        assert_eq!(c.min_frames, 128);
        assert_eq!(c.max_frames, 512);
    }

    #[test]
    fn call_transport_reports_position_at_offset() {
        let info = call_transport_info(&ctx(1000), 20, None, None);
        assert_eq!(info.status(), TransportStatus::Playing);
        assert_eq!(info.position(), MediaTime::new(1020, base()));
        assert_eq!(info.loop_range(), None);
    }

    #[test]
    fn call_transport_musical_requires_playing_and_both_sources() {
        let mut tempo_builder = ruviform_media_core::TempoMapBuilder::new();
        tempo_builder.add_tempo_event(ruviform_media_core::TempoEvent::at(
            ruviform_media_core::BeatPosition::from_int(0),
            150_000,
        ));
        let map = tempo_builder.build().unwrap();
        let ppqn = Ppqn::new(480).unwrap();

        let playing = call_transport_info(&ctx(0), 0, Some(&map), Some(ppqn));
        let musical = playing.musical().expect("playing complete source");
        assert_eq!(musical.position_ticks, 0);
        assert_eq!(musical.bpm_milli, 150_000);
        assert_eq!(musical.ppqn, 480);

        assert!(
            call_transport_info(&ctx(0), 0, None, Some(ppqn))
                .musical()
                .is_none()
        );
        assert!(
            call_transport_info(&ctx(0), 0, Some(&map), None)
                .musical()
                .is_none()
        );
        for status in [TransportStatus::Stopped, TransportStatus::Paused] {
            let mut c = ctx(0);
            c.status = status;
            assert!(
                call_transport_info(&c, 0, Some(&map), Some(ppqn))
                    .musical()
                    .is_none(),
                "{status:?} must not carry musical timing"
            );
        }
    }

    #[test]
    fn call_transport_carries_loop_range() {
        let mut c = ctx(0);
        c.loop_ticks = Some((100, 356));
        let info = call_transport_info(&c, 0, None, None);
        let r = info.loop_range().unwrap();
        assert_eq!(r.start(), MediaTime::new(100, base()));
        assert_eq!(r.end(), MediaTime::new(356, base()));
    }

    #[test]
    fn exact_position_survives_legacy_projection_failure() {
        let mut tempo_builder = ruviform_media_core::TempoMapBuilder::new();
        tempo_builder.add_tempo_event(ruviform_media_core::TempoEvent::at(
            ruviform_media_core::BeatPosition::from_int(0),
            999_999_999,
        ));
        let map = tempo_builder.build().unwrap();
        let ppqn = Ppqn::new(480).unwrap();
        let mut context = ctx(10_000_000_000_000);
        context.position_base = TimeBase::new(1, 1).unwrap();
        let position = context.position();

        let exact = map
            .media_to_beat(position)
            .expect("exact media-to-beat conversion succeeds");
        assert!(
            map.time_info(exact, ppqn).is_err(),
            "test requires legacy tick projection overflow"
        );

        let info = call_transport_info(&context, 0, Some(&map), Some(ppqn));
        assert_eq!(info.exact_musical_position(), Some(exact));
        assert_eq!(info.musical(), None);
    }

    #[test]
    fn ppqn_conversion_preserves_half_frame_phase() {
        let mut tempo_builder = ruviform_media_core::TempoMapBuilder::new();
        tempo_builder.add_tempo_event(ruviform_media_core::TempoEvent::at(
            ruviform_media_core::BeatPosition::from_int(0),
            3_000_000,
        ));
        let map = tempo_builder.build().unwrap();
        let project_ppqn = Ppqn::new(480).unwrap();
        let adapter_ppqn = ruviform_media_core::PPQN;
        let expected_legacy = [(7_603, 3_802), (7_605, 3_802), (7_681, 3_840)];

        for (frame, legacy_ticks) in expected_legacy {
            let info = call_transport_info(&ctx(frame), 0, Some(&map), Some(project_ppqn));
            let musical = info.musical().expect("complete musical source");
            assert_eq!(musical.position_ticks, legacy_ticks);
            let exact = info
                .exact_musical_position()
                .expect("exact musical position");
            assert_eq!(
                exact,
                ruviform_media_core::BeatPosition::new(
                    frame,
                    u32::from(adapter_ppqn.ticks_per_quarter())
                )
                .unwrap()
            );
            let adapter_position = exact.numerator() * i64::from(adapter_ppqn.ticks_per_quarter())
                / i64::from(exact.denominator());
            assert_eq!(
                adapter_position, frame,
                "half-frame phase must survive project PPQN480 to adapter PPQN960 conversion"
            );
        }
    }

    #[test]
    fn event_list_offsets_are_process_relative() {
        // Span [100,256): event at engine frame 120 lands at offset 20
        // in a call starting at 100; event at 100 lands at 0.
        let sp = span(100, 256, 0);
        let plan = plan_of(&[(0, 1, 10), (20, 2, 20)]);
        let events = &plan.events[..];
        let mut scratch = scratch();
        let call_start = EngineFrame::new(ClockEpochId::new(0), 100);
        let list = build_call_event_list(&sp, events, call_start, 156, &mut scratch, kind).unwrap();
        let offsets: Vec<u32> = list.iter().map(Event::frame_offset).collect();
        assert_eq!(offsets, vec![0, 20]);
    }

    #[test]
    fn events_outside_call_window_are_skipped() {
        let sp = span(100, 256, 0);
        // Event at pos 156 → engine 256 → outside this call (belongs to
        // the next callback's span).
        let plan = plan_of(&[(155, 1, 1), (156, 2, 2)]);
        let events = &plan.events[..];
        let mut scratch = scratch();
        let call_start = EngineFrame::new(ClockEpochId::new(0), 100);
        let list = build_call_event_list(&sp, events, call_start, 156, &mut scratch, kind).unwrap();
        let offsets: Vec<u32> = list.iter().map(Event::frame_offset).collect();
        assert_eq!(offsets, vec![155]);
    }
}
