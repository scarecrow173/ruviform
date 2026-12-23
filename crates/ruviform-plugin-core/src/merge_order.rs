//! Sparse same-offset ordering solver used by `event::merge_call_events`.
//!
//! The solver never stores metadata in `Event::reserved`. All mutable
//! solver state lives in the explicit fixed-size `u16` scratch supplied
//! by the merge caller.

use ruviform_media_core::{MidiKind, NoteIdentity};

use crate::{Event, EventKind, MAX_MERGE_SOURCES, MAX_SOLVED_SAME_OFFSET_RUN, PitchChaseSources};

#[derive(Clone, Copy)]
pub(crate) struct SourceOrder {
    pub generated: u32,
    pub pitch_chase: Option<PitchChaseSources>,
}

pub(crate) const NOTE_KEY_DOMAIN_LEN: usize = 1 << 15;
pub(crate) const ORDER_SINGLE_ARRAY_WORDS: usize = 11 * MAX_SOLVED_SAME_OFFSET_RUN;
pub(crate) const ORDER_GROUP_ARRAY_WORDS: usize =
    2 * MAX_MERGE_SOURCES * MAX_SOLVED_SAME_OFFSET_RUN;
pub(crate) const ORDER_EDGE_ARRAY_WORDS: usize = 2 * 3 * MAX_SOLVED_SAME_OFFSET_RUN;

const ORDER_NONE: u16 = u16::MAX;
const HARD_EDGE_FACTOR: usize = 3;
const PITCH_CHANNEL_COUNT: usize = 16 * 16;
const _: () = assert!(PITCH_CHANNEL_COUNT <= MAX_SOLVED_SAME_OFFSET_RUN);

pub(crate) struct OrderScratch<'a> {
    key_masks: &'a mut [u16],
    hard_indegree: &'a mut [u16],
    fail_indegree: &'a mut [u16],
    rank: &'a mut [u16],
    status: &'a mut [u16],
    ready_heap: &'a mut [u16],
    hard_ready_heap: &'a mut [u16],
    note_sorted: &'a mut [u16],
    identity_group: &'a mut [u16],
    next_on: &'a mut [u16],
    control_sorted: &'a mut [u16],
    hard_adjacency_head: &'a mut [u16],
    group_on_head: &'a mut [u16],
    group_off_count: &'a mut [u16],
    hard_edge_to: &'a mut [u16],
    hard_edge_next: &'a mut [u16],
}

impl<'a> OrderScratch<'a> {
    pub(crate) fn new(words: &'a mut [u16]) -> Self {
        let (key_masks, rest) = words.split_at_mut(NOTE_KEY_DOMAIN_LEN);
        let (hard_indegree, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (fail_indegree, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (rank, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (status, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (ready_heap, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (hard_ready_heap, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (note_sorted, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (identity_group, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (next_on, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (control_sorted, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let (hard_adjacency_head, rest) = rest.split_at_mut(MAX_SOLVED_SAME_OFFSET_RUN);
        let group_len = MAX_MERGE_SOURCES * MAX_SOLVED_SAME_OFFSET_RUN;
        let (group_on_head, rest) = rest.split_at_mut(group_len);
        let (group_off_count, rest) = rest.split_at_mut(group_len);
        let edge_len = HARD_EDGE_FACTOR * MAX_SOLVED_SAME_OFFSET_RUN;
        let (hard_edge_to, rest) = rest.split_at_mut(edge_len);
        let (hard_edge_next, _) = rest.split_at_mut(edge_len);
        Self {
            key_masks,
            hard_indegree,
            fail_indegree,
            rank,
            status,
            ready_heap,
            hard_ready_heap,
            note_sorted,
            identity_group,
            next_on,
            control_sorted,
            hard_adjacency_head,
            group_on_head,
            group_off_count,
            hard_edge_to,
            hard_edge_next,
        }
    }
}

fn source_is_generated(generated_sources: u32, source: u8) -> bool {
    generated_sources & (1u32 << source) != 0
}

/// The note-state identity relevant to generated same-identity causality.
/// Poly-pressure and other note-keyed non-state messages do not affect
/// note lifetime and therefore do not participate in this hard edge.
fn note_state_ledger_key(event: Event) -> Option<NoteIdentity> {
    match event.kind() {
        EventKind::Midi(midi) if midi.effective_note_state().is_some() => midi.ledger_key(),
        _ => None,
    }
}

fn event_is_note_off(event: Event) -> bool {
    match event.kind() {
        EventKind::Midi(midi) => midi.is_note_off(),
        _ => false,
    }
}

fn event_is_note_on(event: Event) -> bool {
    match event.kind() {
        EventKind::Midi(midi) => matches!(midi.effective_note_state(), Some(true)),
        _ => false,
    }
}

/// Compresses a note-state identity for the direct fast-path table.
/// Note On/Off ledger identities are wire-derived and therefore never
/// carry a supplier `note_id`; group/channel/key is the full identity.
fn note_key_index(key: NoteIdentity) -> u16 {
    u16::from(key.key.get())
        | (u16::from(key.channel.get()) << 7)
        | (u16::from(key.group.get()) << 11)
}

/// A stateful parameter/control target whose cross-source ordering is
/// semantic precedence. Command-like MIDI messages without a persistent
/// value target (for example per-note management and note attributes)
/// are outside this class.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ControlTarget {
    Param(u32),
    MidiControlChange(u8, u8, u8),
    MidiPitchBend(u8, u8),
    MidiPolyPressure(u8, u8, u8),
    MidiChannelPressure(u8, u8),
    MidiProgram(u8, u8),
    MidiPerNoteControlChange(u8, u8, u8, u8, u8),
    MidiPerNotePitchBend(u8, u8, u8),
    MidiRegisteredController(u8, u8, u8, u16),
    MidiNoteExpression(u8, u8, u8, (bool, u32), u8),
}

fn control_target(event: Event) -> Option<ControlTarget> {
    match event.kind() {
        EventKind::ParamValue(param) => Some(ControlTarget::Param(param.param_id.0)),
        EventKind::Midi(midi) => {
            let group = midi.group.get();
            let channel = midi.channel.get();
            match midi.kind {
                MidiKind::ControlChange { controller, .. } => Some(
                    ControlTarget::MidiControlChange(group, channel, controller.get()),
                ),
                MidiKind::PitchBend { .. } => Some(ControlTarget::MidiPitchBend(group, channel)),
                MidiKind::PolyPressure { key, .. } => {
                    Some(ControlTarget::MidiPolyPressure(group, channel, key.get()))
                }
                MidiKind::ChannelPressure { .. } => {
                    Some(ControlTarget::MidiChannelPressure(group, channel))
                }
                MidiKind::ProgramChange { .. } | MidiKind::BankedProgramChange { .. } => {
                    Some(ControlTarget::MidiProgram(group, channel))
                }
                MidiKind::PerNoteControlChange {
                    key, controller, ..
                } => Some(ControlTarget::MidiPerNoteControlChange(
                    group,
                    channel,
                    key.get(),
                    controller.space.code(),
                    controller.index,
                )),
                MidiKind::PerNotePitchBend { key, .. } => Some(
                    ControlTarget::MidiPerNotePitchBend(group, channel, key.get()),
                ),
                MidiKind::RegisteredController { space, number, .. } => {
                    Some(ControlTarget::MidiRegisteredController(
                        group,
                        channel,
                        space.code(),
                        number.get(),
                    ))
                }
                MidiKind::NoteExpression {
                    key, note_id, kind, ..
                } => Some(ControlTarget::MidiNoteExpression(
                    group,
                    channel,
                    key.get(),
                    (note_id.is_some(), note_id.map_or(0, |id| id.0)),
                    kind.code(),
                )),
                _ => None,
            }
        }
    }
}

fn add_hard_edge(scratch: &mut OrderScratch<'_>, edge_count: &mut usize, from: usize, to: usize) {
    debug_assert_ne!(from, to);
    debug_assert!(*edge_count < scratch.hard_edge_to.len());
    if *edge_count >= scratch.hard_edge_to.len() {
        return;
    }
    let edge = *edge_count;
    *edge_count += 1;
    scratch.hard_edge_to[edge] = u16::try_from(to).unwrap_or(ORDER_NONE);
    scratch.hard_edge_next[edge] = scratch.hard_adjacency_head[from];
    scratch.hard_adjacency_head[from] = u16::try_from(edge).unwrap_or(ORDER_NONE);
    scratch.hard_indegree[to] += 1;
}

fn build_authored_source_edges(
    run_src: &[u8],
    generated_sources: u32,
    scratch: &mut OrderScratch<'_>,
    edge_count: &mut usize,
) {
    let mut last = [ORDER_NONE; MAX_MERGE_SOURCES];
    for (index, source) in run_src.iter().copied().enumerate() {
        if source_is_generated(generated_sources, source) {
            continue;
        }
        let slot = usize::from(source);
        let previous = last[slot];
        if previous != ORDER_NONE {
            add_hard_edge(scratch, edge_count, usize::from(previous), index);
        }
        last[slot] = u16::try_from(index).unwrap_or(ORDER_NONE);
    }
}

fn compare_note_indices(a: usize, b: usize, run: &[Event], run_src: &[u8]) -> core::cmp::Ordering {
    note_state_ledger_key(run[a])
        .cmp(&note_state_ledger_key(run[b]))
        .then(run_src[a].cmp(&run_src[b]))
        .then(a.cmp(&b))
}

fn build_note_constraints(
    run: &[Event],
    run_src: &[u8],
    generated_sources: u32,
    source_count: usize,
    scratch: &mut OrderScratch<'_>,
    edge_count: &mut usize,
) {
    let mut note_count = 0usize;
    for (index, event) in run.iter().copied().enumerate() {
        if note_state_ledger_key(event).is_some() {
            scratch.note_sorted[note_count] = u16::try_from(index).unwrap_or(ORDER_NONE);
            note_count += 1;
        }
    }
    if note_count == 0 {
        return;
    }
    scratch.note_sorted[..note_count].sort_unstable_by(|a, b| {
        compare_note_indices(usize::from(*a), usize::from(*b), run, run_src)
    });

    let mut position = 0usize;
    let mut group_count = 0usize;
    while position < note_count {
        let first_index = usize::from(scratch.note_sorted[position]);
        let first_key = note_state_ledger_key(run[first_index]);
        let mut end = position + 1;
        while end < note_count {
            let index = usize::from(scratch.note_sorted[end]);
            if note_state_ledger_key(run[index]) != first_key {
                break;
            }
            end += 1;
        }

        let group = group_count;
        group_count += 1;
        let group_base = group * MAX_MERGE_SOURCES;
        for source in 0..source_count {
            scratch.group_on_head[group_base + source] = ORDER_NONE;
            scratch.group_off_count[group_base + source] = 0;
        }
        let mut generated_tail = [ORDER_NONE; MAX_MERGE_SOURCES];
        for sorted_position in position..end {
            let index = usize::from(scratch.note_sorted[sorted_position]);
            let source = usize::from(run_src[index]);
            scratch.identity_group[index] = u16::try_from(group).unwrap_or(ORDER_NONE);
            if source_is_generated(generated_sources, run_src[index]) {
                let previous = generated_tail[source];
                if previous != ORDER_NONE {
                    add_hard_edge(scratch, edge_count, usize::from(previous), index);
                }
                generated_tail[source] = u16::try_from(index).unwrap_or(ORDER_NONE);
            }
            if event_is_note_on(run[index]) {
                scratch.next_on[index] = scratch.group_on_head[group_base + source];
                scratch.group_on_head[group_base + source] =
                    u16::try_from(index).unwrap_or(ORDER_NONE);
            } else {
                scratch.group_off_count[group_base + source] += 1;
            }
        }

        let total_offs: u16 = (0..source_count)
            .map(|source| scratch.group_off_count[group_base + source])
            .sum();
        for sorted_position in position..end {
            let index = usize::from(scratch.note_sorted[sorted_position]);
            if event_is_note_on(run[index]) {
                let source = usize::from(run_src[index]);
                scratch.fail_indegree[index] =
                    total_offs - scratch.group_off_count[group_base + source];
            }
        }
        position = end;
    }
}

fn compare_control_indices(
    a: usize,
    b: usize,
    run: &[Event],
    run_src: &[u8],
) -> core::cmp::Ordering {
    control_target(run[a])
        .cmp(&control_target(run[b]))
        .then(run_src[a].cmp(&run_src[b]))
        .then(a.cmp(&b))
}

fn build_control_precedence_edges(
    run: &[Event],
    run_src: &[u8],
    source_count: usize,
    scratch: &mut OrderScratch<'_>,
    edge_count: &mut usize,
) {
    let mut control_count = 0usize;
    for (index, event) in run.iter().copied().enumerate() {
        if control_target(event).is_some() {
            scratch.control_sorted[control_count] = u16::try_from(index).unwrap_or(ORDER_NONE);
            control_count += 1;
        }
    }
    if control_count == 0 {
        return;
    }
    scratch.control_sorted[..control_count].sort_unstable_by(|a, b| {
        compare_control_indices(usize::from(*a), usize::from(*b), run, run_src)
    });

    let mut position = 0usize;
    while position < control_count {
        let first_index = usize::from(scratch.control_sorted[position]);
        let first_target = control_target(run[first_index]);
        let mut end = position + 1;
        while end < control_count {
            let index = usize::from(scratch.control_sorted[end]);
            if control_target(run[index]) != first_target {
                break;
            }
            end += 1;
        }

        let mut first = [ORDER_NONE; MAX_MERGE_SOURCES];
        let mut last = [ORDER_NONE; MAX_MERGE_SOURCES];
        for sorted_position in position..end {
            let index = usize::from(scratch.control_sorted[sorted_position]);
            let source = usize::from(run_src[index]);
            if first[source] == ORDER_NONE {
                first[source] = u16::try_from(index).unwrap_or(ORDER_NONE);
            }
            if last[source] != ORDER_NONE {
                add_hard_edge(scratch, edge_count, usize::from(last[source]), index);
            }
            last[source] = u16::try_from(index).unwrap_or(ORDER_NONE);
        }
        let mut previous_source = None;
        for (source, first_index) in first.iter().copied().enumerate().take(source_count) {
            if first_index == ORDER_NONE {
                continue;
            }
            if let Some(previous) = previous_source {
                add_hard_edge(
                    scratch,
                    edge_count,
                    usize::from(last[previous]),
                    usize::from(first_index),
                );
            }
            previous_source = Some(source);
        }
        position = end;
    }
}

fn pitch_channel(midi: ruviform_media_core::MidiEvent) -> usize {
    usize::from(midi.group.get()) * 16 + usize::from(midi.channel.get())
}

// A single hard predecessor per generated attack. The index is reusable
// after constructing the ordinary control chains; this adds no workspace
// or heap allocation. The pitch predecessor targets a Note On, never a
// controller target, so it does not consume capacity from both edge roles.
fn build_pitch_chase_edges(
    run: &[Event],
    run_src: &[u8],
    pitch: PitchChaseSources,
    scratch: &mut OrderScratch<'_>,
    edge_count: &mut usize,
) {
    if !run_src.iter().any(|&src| usize::from(src) == pitch.chase) {
        return;
    }
    // key_masks was cleared by run_needs_solver. Map each reconstructed
    // attack to its identity. note_sorted is spare after build_note_constraints.
    for (i, (&e, &src)) in run.iter().zip(run_src).enumerate() {
        if usize::from(src) == pitch.chase
            && event_is_note_on(e)
            && let Some(key) = note_state_ledger_key(e)
        {
            scratch.key_masks[usize::from(note_key_index(key))] = u16::try_from(i + 1).unwrap_or(0);
            scratch.note_sorted[i] = ORDER_NONE;
        }
    }

    scratch.control_sorted[..PITCH_CHANNEL_COUNT].fill(ORDER_NONE);
    for (i, (&e, &src)) in run.iter().zip(run_src).enumerate() {
        let EventKind::Midi(midi) = e.kind() else {
            continue;
        };
        if usize::from(src) == pitch.plan
            && (matches!(
                midi.kind,
                MidiKind::PitchBend { .. }
                    | MidiKind::ChannelPressure { .. }
                    | MidiKind::ProgramChange { .. }
            ) || matches!(midi.kind, MidiKind::ControlChange { controller, .. } if controller.get()==64))
        {
            scratch.control_sorted[pitch_channel(midi)] = u16::try_from(i).unwrap_or(ORDER_NONE);
        }
        if !matches!(midi.kind, MidiKind::PolyPressure { .. }) {
            continue;
        }
        let Some(key) = midi.ledger_key() else {
            continue;
        };
        let encoded = scratch.key_masks[usize::from(note_key_index(key))];
        if encoded == 0 {
            continue;
        }
        let attack = usize::from(encoded - 1);
        if usize::from(src) == pitch.chase {
            add_hard_edge(scratch, edge_count, attack, i);
        } else if usize::from(src) == pitch.plan && scratch.note_sorted[attack] == ORDER_NONE {
            // Only insert into the authored sequence; never reorder it.
            // A live key has to exist before its first landing-frame
            // expression. Later channel updates retain their authored place.
            let prior = scratch.control_sorted[pitch_channel(midi)];
            if prior != ORDER_NONE {
                add_hard_edge(scratch, edge_count, usize::from(prior), attack);
            }
            add_hard_edge(scratch, edge_count, attack, i);
            scratch.note_sorted[attack] = u16::try_from(i).unwrap_or(ORDER_NONE);
        }
    }
    for (i, (&e, &src)) in run.iter().zip(run_src).enumerate() {
        if usize::from(src) != pitch.chase || !event_is_note_on(e) {
            continue;
        }
        if let EventKind::Midi(midi) = e.kind()
            && let Some(key) = midi.ledger_key()
        {
            let last = scratch.control_sorted[pitch_channel(midi)];
            if scratch.note_sorted[i] == ORDER_NONE && last != ORDER_NONE {
                add_hard_edge(scratch, edge_count, usize::from(last), i);
            }
            scratch.key_masks[usize::from(note_key_index(key))] = 0;
        }
    }
}

fn heap_push(heap: &mut [u16], len: &mut usize, value: u16) {
    let mut index = *len;
    heap[index] = value;
    *len += 1;
    while index > 0 {
        let parent = (index - 1) / 2;
        if heap[parent] <= heap[index] {
            break;
        }
        heap.swap(parent, index);
        index = parent;
    }
}

fn heap_pop(heap: &mut [u16], len: &mut usize) -> Option<u16> {
    if *len == 0 {
        return None;
    }
    let root = heap[0];
    *len -= 1;
    if *len > 0 {
        heap[0] = heap[*len];
        let mut index = 0usize;
        loop {
            let left = index * 2 + 1;
            let right = left + 1;
            let mut smallest = index;
            if left < *len && heap[left] < heap[smallest] {
                smallest = left;
            }
            if right < *len && heap[right] < heap[smallest] {
                smallest = right;
            }
            if smallest == index {
                break;
            }
            heap.swap(index, smallest);
            index = smallest;
        }
    }
    Some(root)
}

/// Whether this run needs the solver at all. The scan is linear and
/// keyed by the finite MIDI 1.0 note-state domain. Generated sources
/// force the solver even without a collision because their unconstrained
/// relative order is part of the ordering contract. The second scan
/// resets every direct-table entry it observes; duplicate keys simply
/// observe zero after the first reset, so no positional touched-list is
/// needed and arbitrarily long fast-path runs remain linear.
fn run_needs_solver(
    run: &[Event],
    run_src: &[u8],
    generated_sources: u32,
    scratch: &mut OrderScratch<'_>,
) -> bool {
    let mut has_generated = false;
    for (index, event) in run.iter().copied().enumerate() {
        if source_is_generated(generated_sources, run_src[index]) {
            has_generated = true;
        }
        let Some(key) = note_state_ledger_key(event) else {
            continue;
        };
        let key_index = usize::from(note_key_index(key));
        let bit = 1u16 << run_src[index];
        if event_is_note_off(event) {
            scratch.key_masks[key_index] |= bit;
        } else {
            scratch.key_masks[key_index] |= bit << 8;
        }
    }

    let mut collision = false;
    for event in run.iter().copied() {
        let Some(key) = note_state_ledger_key(event) else {
            continue;
        };
        let key_index = usize::from(note_key_index(key));
        let masks = scratch.key_masks[key_index];
        let off_sources = masks & 0x00ff;
        let on_sources = masks >> 8;
        if off_sources != 0
            && on_sources != 0
            && !(off_sources == on_sources && off_sources.is_power_of_two())
        {
            collision = true;
        }
        scratch.key_masks[key_index] = 0;
    }
    has_generated || collision
}

/// Applies the same-offset ordering constraints in place. Returns
/// `(fail_safe_sacrificed, ordering_overflow)`, where overflow counts
/// events in runs too large for the solver bound; those events remain
/// in stable input order and are never dropped by the ordering pass.
pub(crate) fn apply_note_off_priority(
    events: &mut [Event],
    event_src: &mut [u8],
    order: SourceOrder,
    source_count: usize,
    order_scratch: &mut [u16],
) -> (usize, usize) {
    let mut scratch = OrderScratch::new(order_scratch);
    // The direct key table is initialized lazily for the first run that
    // can need collision detection; single-event runs cannot collide.
    // Runs reset the entries they touch, so one clear covers the merge.
    let mut key_table_ready = false;
    let mut sacrificed = 0usize;
    let mut ordering_overflow = 0usize;
    let mut start = 0usize;
    while start < events.len() {
        let offset = events[start].frame_offset();
        let mut end = start + 1;
        while end < events.len() && events[end].frame_offset() == offset {
            end += 1;
        }
        if end - start > 1 && !key_table_ready {
            scratch.key_masks.fill(0);
            key_table_ready = true;
        }
        if end - start <= MAX_SOLVED_SAME_OFFSET_RUN {
            sacrificed += note_off_priority_run(
                &mut events[start..end],
                &mut event_src[start..end],
                order,
                source_count,
                &mut scratch,
            );
        } else if run_needs_solver(
            &events[start..end],
            &event_src[start..end],
            order.generated,
            &mut scratch,
        ) {
            ordering_overflow += end - start;
        }
        start = end;
    }
    (sacrificed, ordering_overflow)
}

fn pop_unassigned(heap: &mut [u16], len: &mut usize, status: &[u16]) -> Option<usize> {
    while let Some(candidate) = heap_pop(heap, len) {
        let index = usize::from(candidate);
        if status[index] == 0 {
            return Some(index);
        }
    }
    None
}

fn release_hard_successors(
    pick: usize,
    len: usize,
    scratch: &mut OrderScratch<'_>,
    ready_len: &mut usize,
    hard_len: &mut usize,
) {
    let mut edge = scratch.hard_adjacency_head[pick];
    while edge != ORDER_NONE {
        let edge_index = usize::from(edge);
        let target = usize::from(scratch.hard_edge_to[edge_index]);
        if scratch.status[target] == 0 {
            debug_assert!(scratch.hard_indegree[target] > 0);
            scratch.hard_indegree[target] -= 1;
            if scratch.hard_indegree[target] == 0 {
                let target16 = u16::try_from(target).unwrap_or(ORDER_NONE);
                heap_push(&mut scratch.hard_ready_heap[..len], hard_len, target16);
                if scratch.fail_indegree[target] == 0 {
                    heap_push(&mut scratch.ready_heap[..len], ready_len, target16);
                }
            }
        }
        edge = scratch.hard_edge_next[edge_index];
    }
}

fn release_fail_safe_successors(
    pick: usize,
    run: &[Event],
    run_src: &[u8],
    source_count: usize,
    len: usize,
    scratch: &mut OrderScratch<'_>,
    ready_len: &mut usize,
) {
    if !event_is_note_off(run[pick]) {
        return;
    }
    let group = usize::from(scratch.identity_group[pick]);
    if group == usize::from(ORDER_NONE) {
        return;
    }
    let group_base = group * MAX_MERGE_SOURCES;
    for source in 0..source_count {
        if source == usize::from(run_src[pick]) {
            continue;
        }
        let mut target = scratch.group_on_head[group_base + source];
        while target != ORDER_NONE {
            let target_index = usize::from(target);
            if scratch.status[target_index] == 0 {
                debug_assert!(scratch.fail_indegree[target_index] > 0);
                scratch.fail_indegree[target_index] -= 1;
                if scratch.fail_indegree[target_index] == 0
                    && scratch.hard_indegree[target_index] == 0
                {
                    heap_push(&mut scratch.ready_heap[..len], ready_len, target);
                }
            }
            target = scratch.next_on[target_index];
        }
    }
}

fn cycle_sort_by_rank(run: &mut [Event], run_src: &mut [u8], rank: &mut [u16]) {
    let len = run.len();
    let mut index = 0usize;
    while index < len {
        let target = usize::from(rank[index]);
        if target >= len {
            debug_assert!(target < len, "ordering solver rank out of range");
            index += 1;
            continue;
        }
        if target == index {
            index += 1;
        } else {
            run.swap(index, target);
            run_src.swap(index, target);
            rank.swap(index, target);
        }
    }
}

/// Resolves one same-offset run with a sparse keyed constraint graph.
/// Hard authored/generated/precedence edges are materialized as chains;
/// dense fail-safe successors are traversed through per-identity/source
/// Note On lists, so their cost follows actual edges rather than all
/// event pairs. The min-heaps select the lowest stable-input index in
/// `O(log n)` per ready transition.
fn note_off_priority_run(
    run: &mut [Event],
    run_src: &mut [u8],
    order: SourceOrder,
    source_count: usize,
    scratch: &mut OrderScratch<'_>,
) -> usize {
    let len = run.len();
    if len < 2 {
        return 0;
    }
    debug_assert!(len <= MAX_SOLVED_SAME_OFFSET_RUN);
    if !run_needs_solver(run, run_src, order.generated, scratch) {
        return 0;
    }

    for index in 0..len {
        scratch.hard_indegree[index] = 0;
        scratch.fail_indegree[index] = 0;
        scratch.status[index] = 0;
        scratch.next_on[index] = ORDER_NONE;
        scratch.hard_adjacency_head[index] = ORDER_NONE;
    }
    let mut edge_count = 0usize;
    build_authored_source_edges(run_src, order.generated, scratch, &mut edge_count);
    build_note_constraints(
        run,
        run_src,
        order.generated,
        source_count,
        scratch,
        &mut edge_count,
    );
    build_control_precedence_edges(run, run_src, source_count, scratch, &mut edge_count);
    if let Some(pitch) = order.pitch_chase {
        build_pitch_chase_edges(run, run_src, pitch, scratch, &mut edge_count);
    }

    let mut ready_len = 0usize;
    let mut hard_len = 0usize;
    for index in 0..len {
        if scratch.hard_indegree[index] == 0 {
            let index16 = u16::try_from(index).unwrap_or(ORDER_NONE);
            heap_push(&mut scratch.hard_ready_heap[..len], &mut hard_len, index16);
            if scratch.fail_indegree[index] == 0 {
                heap_push(&mut scratch.ready_heap[..len], &mut ready_len, index16);
            }
        }
    }

    let mut assigned = 0usize;
    let mut sacrificed = 0usize;
    while assigned < len {
        let ready_pick = pop_unassigned(
            &mut scratch.ready_heap[..len],
            &mut ready_len,
            scratch.status,
        );
        let (pick, used_fallback) = if let Some(pick) = ready_pick {
            (pick, false)
        } else {
            let Some(pick) = pop_unassigned(
                &mut scratch.hard_ready_heap[..len],
                &mut hard_len,
                scratch.status,
            ) else {
                break;
            };
            (pick, true)
        };
        if used_fallback {
            sacrificed += usize::from(scratch.fail_indegree[pick]);
        }
        scratch.status[pick] = 1;
        scratch.rank[pick] = u16::try_from(assigned).unwrap_or(ORDER_NONE);
        assigned += 1;
        release_hard_successors(pick, len, scratch, &mut ready_len, &mut hard_len);
        release_fail_safe_successors(
            pick,
            run,
            run_src,
            source_count,
            len,
            scratch,
            &mut ready_len,
        );
    }

    cycle_sort_by_rank(run, run_src, scratch.rank);
    sacrificed
}
