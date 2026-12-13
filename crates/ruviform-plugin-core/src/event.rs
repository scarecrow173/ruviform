//! Sample-accurate events: the [`Event`] value type, its [`EventKind`]
//! payload and the borrowed, validity-checked [`EventList`] handed to
//! processing callbacks.
//!
//! ## List semantics
//!
//! An [`EventList`] is the wire form of per-block events and defines:
//!
//! - **Ordering** — events are sorted by frame offset
//!   (non-decreasing). [`EventList::new`] *rejects* unsorted input; an
//!   adapter that receives unsorted host events must either pre-sort
//!   ([`sort_events_by_frame_offset`] is stable and allocation-free
//!   over a caller-provided scratch, preserving the order of
//!   same-offset events) or refuse the block.
//! - **Offset representation** — an event offset is a *within-block
//!   frame offset* bounded by `offset < block_frames`. Absolute
//!   [`MediaTime`] positions are deliberately **not** the wire
//!   representation: the block start is implicit in the processing
//!   call, so only the in-block delta is carried.
//! - **Zero-frame flushing** — a zero-frame block cannot contain
//!   offsets at all, so the bound degenerates to `offset == 0`: every
//!   listed event is due *now* and is applied immediately (flushed).
//!   Non-zero offsets in a zero-frame list are rejected.
//! - **Same-offset conflicts** — stable sorting preserves the source
//!   order of events that share a `frame_offset`. For two
//!   [`ParamEvent`]s that target the *same* [`ParamId`] at the same
//!   offset, the neutral application semantics are **last-wins**: the
//!   later event in list order is the effective value (processors
//!   apply changes in list order without interpolation). Events for
//!   *different* `ParamId`s at the same offset are independent and
//!   both apply.
//! - **Process status / tail** — the neutral [`ProcessResult`] mapping
//!   lives in [`crate::processor`]; adapters translate it to each
//!   standard's own status codes.
//!
//! [`MediaTime`]: ruviform_media_core::MediaTime

use ruviform_media_core::{Error, MidiEvent, NoteIdentity, Result};

use crate::param::{ParamId, ParamValue};

/// A parameter change event payload: which parameter moved and to
/// which normalized value.
///
/// **RT contract:** RT-suitable — `Copy` value type.
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::{ParamEvent, ParamId, ParamValue};
///
/// let change = ParamEvent {
///     param_id: ParamId(1),
///     value: ParamValue::new(0.75).unwrap(),
/// };
/// assert_eq!(change.param_id, ParamId(1));
/// ```
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParamEvent {
    /// The parameter that changed.
    pub param_id: ParamId,
    /// The new normalized value (always finite and in `[0.0, 1.0]`,
    /// per the [`ParamValue`] NaN policy).
    pub value: ParamValue,
}

/// The payload of an [`Event`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy — new event kinds may be added without breaking downstream
/// `match` arms.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EventKind {
    /// A normalized parameter change ([`ParamEvent`]).
    ParamValue(ParamEvent),
    /// A channel-voice MIDI message ([`MidiEvent`] from
    /// `ruviform-media-core`). Native timestamps do not ride on the
    /// wire event — the frame offset *is* the delivery time; the
    /// source stamp lives in `TimedInputEvent` upstream.
    Midi(MidiEvent),
}

/// One sample-accurate event: a within-block frame offset plus its
/// [`EventKind`] payload.
///
/// `frame_offset` is raw at construction time; the bound
/// `frame_offset < block_frames` is enforced when events are grouped
/// into an [`EventList`]. `reserved` is an opaque extension field —
/// currently always `[0; 2]` — reserved for future payload kinds
/// (including musical-time data) without breaking the wire shape; the
/// same policy as `TransportSnapshot`'s `reserved` in
/// `ruviform-media-core`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::{Event, EventKind, ParamEvent, ParamId, ParamValue};
///
/// let event = Event::new(
///     128,
///     EventKind::ParamValue(ParamEvent {
///         param_id: ParamId(0),
///         value: ParamValue::new(0.5).unwrap(),
///     }),
/// );
/// assert_eq!(event.frame_offset(), 128);
/// assert_eq!(event.reserved(), [0; 2]);
/// ```
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Event {
    frame_offset: u32,
    kind: EventKind,
    reserved: [u64; 2],
}

impl Event {
    /// Creates an event at `frame_offset` within its block; the offset
    /// bound itself is checked by [`EventList::new`].
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(frame_offset: u32, kind: EventKind) -> Self {
        Self {
            frame_offset,
            kind,
            reserved: [0; 2],
        }
    }

    /// The within-block frame offset — not an absolute position.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn frame_offset(self) -> u32 {
        self.frame_offset
    }

    /// The event payload.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn kind(self) -> EventKind {
        self.kind
    }

    /// Opaque extension reserve (currently always `[0; 2]`). Callers
    /// must not interpret its contents.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn reserved(&self) -> [u64; 2] {
        self.reserved
    }
}

/// A borrowed, validity-checked list of sample-accurate events for one
/// processing block.
///
/// `EventList` enforces the ordering and offset-bound semantics
/// described in the module docs at the boundary: construction scans
/// the slice once (`O(n)`, bounded, allocation-free) and rejects
/// unsorted input or out-of-block offsets. A constructed list is
/// sorted by [`Event::frame_offset`] and every offset satisfies
/// `offset < max(block_frames, 1)`.
///
/// **RT contract:** RT-suitable — borrowed view; construction is a
/// bounded scan with no allocation.
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::{Event, EventKind, EventList, ParamEvent, ParamId, ParamValue};
///
/// let events = [
///     Event::new(0, EventKind::ParamValue(ParamEvent {
///         param_id: ParamId(0), value: ParamValue::new(0.25).unwrap() })),
///     Event::new(64, EventKind::ParamValue(ParamEvent {
///         param_id: ParamId(0), value: ParamValue::new(0.75).unwrap() })),
/// ];
/// let list = EventList::new(&events, 128).unwrap();
/// assert_eq!(list.len(), 2);
///
/// // Unsorted input is rejected — the adapter sorts or refuses.
/// assert!(EventList::new(&[events[1], events[0]], 128).is_err());
/// // Offsets must stay inside the block.
/// assert!(EventList::new(&[events[1]], 64).is_err());
/// ```
#[derive(Copy, Clone, Debug)]
pub struct EventList<'a> {
    events: &'a [Event],
    block_frames: u32,
}

impl<'a> EventList<'a> {
    /// Creates an empty list for a block of `block_frames` frames —
    /// the no-events fast path.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn empty(block_frames: u32) -> Self {
        Self {
            events: &[],
            block_frames,
        }
    }

    /// Validates `events` against the block of `block_frames` frames
    /// and borrows them as a list.
    ///
    /// Offsets must satisfy `offset < block_frames`; when
    /// `block_frames == 0` only `offset == 0` is legal and every listed
    /// event is applied immediately (the zero-frame flush). See the
    /// module docs for the ordering contract — unsorted input is
    /// rejected, not re-ordered.
    ///
    /// **RT contract:** RT-suitable — `O(n)` bounded scan,
    /// allocation-free.
    ///
    /// # Errors
    ///
    /// - `Error::InvalidValue("event_offset")` — an offset reaches or
    ///   exceeds the block bound.
    /// - `Error::InvalidValue("event_order")` — offsets are not in
    ///   non-decreasing order.
    pub fn new(events: &'a [Event], block_frames: u32) -> Result<Self> {
        // A zero-frame block admits exactly offset 0: there is no
        // position inside an empty block, so every event flushes now.
        let bound = block_frames.max(1);
        let mut previous = 0_u32;
        for (index, event) in events.iter().enumerate() {
            let offset = event.frame_offset();
            if offset >= bound {
                return Err(Error::InvalidValue("event_offset"));
            }
            if index > 0 && offset < previous {
                return Err(Error::InvalidValue("event_order"));
            }
            previous = offset;
        }
        Ok(Self {
            events,
            block_frames,
        })
    }

    /// The frame length of the block this list belongs to.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn block_frames(self) -> u32 {
        self.block_frames
    }

    /// Number of events.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn len(self) -> usize {
        self.events.len()
    }

    /// Whether the list is empty.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.events.is_empty()
    }

    /// The events as a slice (sorted by frame offset).
    ///
    /// **RT contract:** RT-suitable — `const` borrow, pure.
    #[must_use]
    pub const fn as_slice(self) -> &'a [Event] {
        self.events
    }

    /// Iterates events in offset order by value.
    ///
    /// **RT contract:** RT-suitable — bounded iteration, no allocation.
    // must_use_candidate: the return `impl ExactSizeIterator` is already
    // must_use via the `Iterator` trait; `#[must_use]` would be double_must_use
    // (1.89-only suggestion, wrong direction).
    #[allow(clippy::must_use_candidate)]
    pub fn iter(self) -> impl ExactSizeIterator<Item = Event> + 'a {
        self.events.iter().copied()
    }
}

/// Sorts `events` by frame offset in place — stable, so the relative
/// order of same-offset events is preserved.
///
/// [`EventList::new`] requires sorted input and rejects unsorted
/// sequences. Adapters that receive unsorted host events normalize
/// them into pre-allocated scratch with this helper before
/// construction: unlike the standard library's stable
/// `sort`/`sort_by_key` (which may allocate auxiliary scratch) and
/// `sort_unstable` (which does not preserve same-offset order), this
/// is a bottom-up merge sort over a caller-provided `scratch` —
/// stable, allocation-free, and `O(n log n)` element moves over the
/// bounded per-block event count (the worst case — fully reversed
/// input — costs `n·⌈log2 n⌉ + 2n` copies, not `n²`).
///
/// `scratch` must be at least `events.len()` long; adapters carry it
/// in per-instance scratch reserved at activation/setup. A shorter
/// scratch is a contract violation handled by a defined fallback —
/// the bounded in-place insertion sort (still stable, still
/// allocation-free).
///
/// **RT contract:** RT-suitable — `O(n log n)` bounded element moves
/// on `Copy` elements, allocation-free when `scratch` is pre-sized.
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::{
///     sort_events_by_frame_offset, Event, EventKind, EventList,
///     ParamEvent, ParamId, ParamValue,
/// };
///
/// let mut events = [
///     Event::new(
///         96,
///         EventKind::ParamValue(ParamEvent {
///             param_id: ParamId(1),
///             value: ParamValue::new(0.5).unwrap(),
///         }),
///     ),
///     Event::new(
///         0,
///         EventKind::ParamValue(ParamEvent {
///             param_id: ParamId(1),
///             value: ParamValue::new(0.25).unwrap(),
///         }),
///     ),
/// ];
/// let mut sort_scratch = events;
/// sort_events_by_frame_offset(&mut events, &mut sort_scratch);
/// assert!(EventList::new(&events, 128).is_ok());
/// ```
pub fn sort_events_by_frame_offset(events: &mut [Event], scratch: &mut [Event]) {
    if scratch.len() < events.len() {
        // Contract violation: the documented precondition is a scratch
        // at least `events.len()` long. Fall back to the bounded
        // in-place sort rather than allocating or panicking.
        insertion_sort_by_frame_offset(events);
        return;
    }
    merge_sort_events(events, &mut scratch[..events.len()]);
}

/// In-place insertion sort — the defined fallback when the merge
/// scratch is undersized. Stable and allocation-free at `O(n²)`.
fn insertion_sort_by_frame_offset(events: &mut [Event]) {
    for index in 1..events.len() {
        let value = events[index];
        let mut hole = index;
        while hole > 0 && events[hole - 1].frame_offset() > value.frame_offset() {
            events[hole] = events[hole - 1];
            hole -= 1;
        }
        events[hole] = value;
    }
}

/// Bottom-up stable merge sort alternating between `events` and
/// `scratch` — `O(n log n)` bounded element copies, allocation-free.
/// Returns the number of element copies performed (worst-case
/// instrumentation for the RT bound).
fn merge_sort_events(events: &mut [Event], scratch: &mut [Event]) -> usize {
    let len = events.len();
    debug_assert_eq!(scratch.len(), len);
    if len < 2 {
        return 0;
    }
    let mut moves = len;
    scratch.copy_from_slice(events);
    // Tracks which buffer currently holds the sorted runs — passes
    // alternate `scratch → events` then `events → scratch`.
    let mut sorted_in_events = false;
    let mut width = 1_usize;
    while width < len {
        if sorted_in_events {
            merge_pass(&*events, scratch, width);
        } else {
            merge_pass(&*scratch, events, width);
        }
        sorted_in_events = !sorted_in_events;
        moves += len;
        width *= 2;
    }
    if !sorted_in_events {
        events.copy_from_slice(scratch);
        moves += len;
    }
    moves
}

/// Merges consecutive `width`-sized run pairs from `src` into `dst`.
fn merge_pass(src: &[Event], dst: &mut [Event], width: usize) {
    let len = src.len();
    let mut start = 0;
    while start < len {
        let mid = start.saturating_add(width).min(len);
        let end = start.saturating_add(2 * width).min(len);
        merge_runs(&src[start..mid], &src[mid..end], &mut dst[start..end]);
        start = end;
    }
}

/// Stable run merge — on equal offsets the left (earlier-arriving)
/// run's element wins, preserving input order.
fn merge_runs(left: &[Event], right: &[Event], dst: &mut [Event]) {
    let (mut left_index, mut right_index, mut out) = (0, 0, 0);
    while left_index < left.len() && right_index < right.len() {
        dst[out] = if left[left_index].frame_offset() <= right[right_index].frame_offset() {
            left_index += 1;
            left[left_index - 1]
        } else {
            right_index += 1;
            right[right_index - 1]
        };
        out += 1;
    }
    let left_rest = left.len() - left_index;
    dst[out..out + left_rest].copy_from_slice(&left[left_index..]);
    dst[out + left_rest..].copy_from_slice(&right[right_index..]);
}

/// Maximum number of ordered sources [`merge_call_events`] combines
/// in one call (release + plan + live uses three).
pub const MAX_MERGE_SOURCES: usize = 8;

/// The reason [`merge_call_events`] rejected its input — a defined
/// rejection. Scratch capacity overflow is *not* an error: it is
/// reported as [`MergeOutcome::truncated`] on an otherwise successful
/// merge.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// More sources than [`MAX_MERGE_SOURCES`] were supplied.
    TooManySources {
        /// The supplied source count.
        count: usize,
    },
}

impl core::fmt::Display for MergeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Self::TooManySources { count } => {
                write!(
                    f,
                    "event merge source count {count} exceeds {MAX_MERGE_SOURCES}"
                )
            }
        }
    }
}

impl core::error::Error for MergeError {}

/// The defined result of [`merge_call_events`]: the retained merged
/// events plus the count that did not fit the caller's scratch.
///
/// **RT contract:** RT-suitable — borrows caller scratch, `Copy`
/// fields only.
#[derive(Debug)]
pub struct MergeOutcome<'a> {
    /// The retained merged events — constraint-resolved merge order, at
    /// most `min(scratch.len(), src_scratch.len())` elements. When the
    /// merge fit entirely this is the whole merged list.
    pub events: &'a mut [Event],
    /// How many merged events exceeded the scratch capacity and were
    /// truncated — always `0` when the merge fit. Truncation drops the
    /// tail of the stable pre-constraint merge order before same-offset
    /// ordering is solved; it never pulls a truncated event back in.
    pub truncated: usize,
}

/// The [`NoteIdentity`] a [`EventKind::Midi`] event tracks, or `None`
/// for non-note events.
fn event_ledger_key(event: Event) -> Option<NoteIdentity> {
    match event.kind() {
        EventKind::Midi(midi) => midi.ledger_key(),
        _ => None,
    }
}

/// Whether `event` is a MIDI note-off for ordering purposes
/// (including the velocity-zero Note-On convention).
fn event_is_note_off(event: Event) -> bool {
    match event.kind() {
        EventKind::Midi(midi) => midi.is_note_off(),
        _ => false,
    }
}

/// Whether `event` is a MIDI note-on for ordering purposes
/// (a velocity-zero Note-On resolves to note-off).
fn event_is_note_on(event: Event) -> bool {
    match event.kind() {
        EventKind::Midi(midi) => matches!(midi.effective_note_state(), Some(true)),
        _ => false,
    }
}

/// Merges ordered event sources into one [`EventList`]-legal run —
/// the single authority for combining scheduled (plan) events with
/// live input events inside one processing block.
///
/// Every source slice must already be sorted by `frame_offset`
/// (non-decreasing) — the [`EventList`] wire invariant the merge
/// preserves. Sources are merged by a stable `k`-way selection; on
/// equal offsets the **earlier source index wins**, so callers
/// ordering their sources `[release, plan, live]` get a deterministic
/// plan-before-live tie-break. That stable order is the input to the
/// scoped Note-Off priority normalization below.
///
/// ## Note-Off priority
///
/// Within a same-offset run, a MIDI note-off that shares its
/// [`NoteIdentity`] with a note-on from a **different** source should be
/// emitted **before** that note-on — the stuck-note fail-safe and
/// retrigger convention. Ordering is decided by a deterministic
/// topological solver over three explicit constraint classes:
///
/// 1. same-source authored order, a hard causal constraint for every
///    event including unrelated keys;
/// 2. same-identity note-state order inside a generated source, also
///    hard so a synthesized attack/release pair cannot invert;
/// 3. cross-source same-identity note-off-before-note-on fail-safe
///    edges.
///
/// The tie-break among unconstrained ready events is the stable merge
/// input order — fixed source order, then each source's sequence order.
/// Because fail-safe edges are real constraints, even ordinary
/// plan/live playback can change cross-source same-frame order when a
/// valid order exists; that is deliberate. Same-source authored order
/// itself remains byte-identical and is never crossed. Velocity-zero
/// Note-Ons count as note-offs per the MIDI 1.0 running-status
/// convention.
///
/// Hard edges always point forward in input order, but fail-safe edges
/// can close a cycle with them (notably degenerate generated/authored
/// same-identity retrigger pairs). The defined cycle resolution emits
/// the earliest hard-ready unresolved event in stable input order and
/// resumes topological solving: only the fail-safe edges still blocking
/// that event are sacrificed, never hard authored or generated
/// same-identity causality. Independent keys are independent edges in
/// the solver; there is no key-insensitive move frontier.
///
/// `scratch` and `src_scratch` bound the merge output: at most
/// `min(scratch.len(), src_scratch.len())` events are retained. The
/// retained set is the stable pre-constraint merge prefix; same-offset
/// constraint solving then reorders that retained window in place. When
/// the merged count exceeds capacity the merge **truncates** instead of
/// failing: [`MergeOutcome::truncated`] reports the shortfall so the
/// loss is observable, never silent. `src_scratch` receives each
/// emitted event's source index (transient provenance used by the
/// collision pass) for the retained window only.
///
/// Note-off priority is applied to the retained window *after*
/// truncation — it can reorder events inside the window but never
/// pulls a truncated event back in.
///
/// **RT contract:** RT-suitable — `O(total · k + run²)` bounded work
/// on `Copy` elements (`k = sources.len()`, run = same-offset group);
/// no allocation.
///
/// # Examples
///
/// ```
/// use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};
/// use ruviform_plugin_core::{
///     merge_call_events, Event, EventKind, ParamEvent, ParamId, ParamValue,
/// };
///
/// let plan = [Event::new(64, EventKind::ParamValue(ParamEvent {
///     param_id: ParamId(0), value: ParamValue::new(0.5).unwrap() }))];
/// let note = |kind| Event::new(64, EventKind::Midi(MidiEvent {
///     group: MidiGroup::ZERO, channel: MidiChannel::new(0).unwrap(), kind }));
/// let live = [
///     note(MidiKind::NoteOn { key: NoteKey::new(60).unwrap(), velocity: 1 }),
///     note(MidiKind::NoteOff { key: NoteKey::new(60).unwrap(), velocity: 0 }),
/// ];
/// let mut scratch = [plan[0]; 8];
/// let mut src_scratch = [0u8; 8];
/// let outcome =
///     merge_call_events(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap();
/// let merged = outcome.events;
/// // plan wins the offset tie; the authored live order is preserved.
/// let offs: Vec<u32> = merged.iter().map(|e| e.frame_offset()).collect();
/// assert_eq!(offs, [64, 64, 64]);
/// assert_eq!(outcome.truncated, 0);
/// ```
pub fn merge_call_events<'a>(
    sources: &[&[Event]],
    scratch: &'a mut [Event],
    src_scratch: &mut [u8],
) -> core::result::Result<MergeOutcome<'a>, MergeError> {
    merge_call_events_with_generated_sources(sources, 0, scratch, src_scratch)
}

/// Variant of [`merge_call_events`] for callers that can distinguish
/// synthesized sources from authored plan/live sources. Bit `i` of
/// `generated_sources` marks `sources[i]` as generated; generated note
/// events may move relative to unrelated events to satisfy the
/// release/retrigger constraint, while authored same-source order is
/// never crossed. This provenance bit is the caller's correctness
/// contract: mark only streams synthesized inside the adapter (for
/// example release/eviction/chase reconstruction), never user-authored
/// plan or live input. Generated streams still keep same-identity note
/// causality internally; movement across their unrelated events is only
/// deterministic merge output ordering, not authored causality.
///
/// Bits outside the supplied source range are ignored. Scratch,
/// truncation, complexity, and error semantics are exactly those of
/// [`merge_call_events`].
pub fn merge_call_events_with_generated_sources<'a>(
    sources: &[&[Event]],
    generated_sources: u32,
    scratch: &'a mut [Event],
    src_scratch: &mut [u8],
) -> core::result::Result<MergeOutcome<'a>, MergeError> {
    if sources.len() > MAX_MERGE_SOURCES {
        return Err(MergeError::TooManySources {
            count: sources.len(),
        });
    }
    let needed: usize = sources.iter().map(|s| s.len()).sum();
    // Defined truncation: emit the stable-merge prefix that fits the
    // smaller scratch; the shortfall is reported on the outcome.
    let capacity = scratch.len().min(src_scratch.len());
    let emitted = needed.min(capacity);
    let out = &mut scratch[..emitted];
    let out_src = &mut src_scratch[..emitted];
    // Stable k-way merge: pick the smallest offset; on ties prefer the
    // earlier source, preserving that source's own arrival order.
    let mut heads = [0usize; MAX_MERGE_SOURCES];
    let mut w = 0usize;
    while w < emitted {
        let mut best: Option<usize> = None;
        let mut best_off = u32::MAX;
        for (s, source) in sources.iter().enumerate() {
            if let Some(event) = source.get(heads[s])
                && event.frame_offset() < best_off
            {
                best = Some(s);
                best_off = event.frame_offset();
            }
        }
        let Some(s) = best else { break };
        out[w] = sources[s][heads[s]];
        out_src[w] = u8::try_from(s).unwrap_or_default();
        heads[s] += 1;
        w += 1;
    }
    debug_assert_eq!(w, emitted);
    apply_note_off_priority(out, out_src, generated_sources);
    Ok(MergeOutcome {
        events: out,
        truncated: needed - emitted,
    })
}

/// Applies the same-offset Note-Off-priority constraints in place.
/// Authored source order is a hard causal constraint; generated note
/// events are the reorderable degree of freedom used for discontinuity
/// reconstruction.
fn apply_note_off_priority(events: &mut [Event], event_src: &mut [u8], generated_sources: u32) {
    let mut start = 0usize;
    while start < events.len() {
        let offset = events[start].frame_offset();
        let mut end = start + 1;
        while end < events.len() && events[end].frame_offset() == offset {
            end += 1;
        }
        note_off_priority_run(
            &mut events[start..end],
            &mut event_src[start..end],
            generated_sources,
        );
        start = end;
    }
}

fn source_is_generated(generated_sources: u32, source: u8) -> bool {
    generated_sources & (1u32 << source) != 0
}

/// High bit of the transient hard-indegree word. A slice cannot contain
/// `isize::MAX + 1` events, so this bit is never part of a real indegree
/// on supported targets; it marks events already assigned an output rank.
const ORDER_ASSIGNED: u64 = 1u64 << 63;

fn order_is_assigned(event: &Event) -> bool {
    event.reserved[0] & ORDER_ASSIGNED != 0
}

fn order_hard_indegree(event: &Event) -> u64 {
    event.reserved[0] & !ORDER_ASSIGNED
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

/// Whether the explicit constraint set contains the hard ordering edge
/// `earlier -> later`. Authored sources keep every same-source pair in
/// input order. Generated sources have no authored causality, but their
/// same-identity note-state order remains hard so reconstruction cannot
/// invert a generated attack/release pair.
fn hard_order_edge(
    earlier: Event,
    later: Event,
    earlier_src: u8,
    later_src: u8,
    generated_sources: u32,
) -> bool {
    if earlier_src != later_src {
        return false;
    }
    if !source_is_generated(generated_sources, earlier_src) {
        return true;
    }
    match (note_state_ledger_key(earlier), note_state_ledger_key(later)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Whether the explicit constraint set contains the fail-safe edge
/// `off -> on` for one note identity across two different sources.
fn fail_safe_edge(off: Event, on: Event, off_src: u8, on_src: u8) -> bool {
    off_src != on_src
        && event_is_note_off(off)
        && event_is_note_on(on)
        && event_ledger_key(off) == event_ledger_key(on)
}

/// Resolves one same-offset run with a deterministic topological sort
/// over the explicit constraint set:
///
/// 1. hard same-source authored order;
/// 2. hard same-identity note-state order inside each generated source;
/// 3. cross-source same-identity note-off-before-note-on fail-safe
///    edges.
///
/// Hard edges always point forward in input order, so they are acyclic.
/// The fail-safe edge set can nevertheless close a cycle with those
/// hard edges (a degenerate generated/authored retrigger pair is the
/// canonical example). When no unresolved event has both indegrees at
/// zero, the resolver emits the earliest hard-ready unresolved event in
/// stable input order and resumes the topological pass. This defined
/// cyclic-subset fallback sacrifices only the fail-safe edges still
/// blocking that event; hard causality is never inverted. Stable input
/// order is itself fixed source order followed by each source's
/// sequence order, which is the deterministic tie-break among otherwise
/// unconstrained events.
///
/// The constraint graph is evaluated lazily from pair predicates rather
/// than materialized. `Event::reserved` carries transient indegree/rank
/// metadata inside the solver and is restored to zero before return, so
/// the pass is allocation-free and `O(run²)` with `O(1)` extra storage.
fn note_off_priority_run(run: &mut [Event], run_src: &mut [u8], generated_sources: u32) {
    let len = run.len();
    if len < 2 {
        return;
    }
    for event in run.iter_mut() {
        event.reserved = [0, 0];
    }

    // Initial indegrees. Hard edges point only forward in input order;
    // fail-safe edges are role-directed and may point backward.
    for i in 0..len {
        let earlier = run[i];
        let earlier_src = run_src[i];
        for j in 0..len {
            if i == j {
                continue;
            }
            let later = run[j];
            if i < j && hard_order_edge(earlier, later, earlier_src, run_src[j], generated_sources)
            {
                run[j].reserved[0] += 1;
            }
            if fail_safe_edge(earlier, later, earlier_src, run_src[j]) {
                run[j].reserved[1] += 1;
            }
        }
    }

    // Kahn selection in stable-input-order scan order. Once assigned, an
    // event's fail-indegree word is reused for its output rank; the event
    // itself no longer participates in readiness or successor updates.
    for rank in 0..len {
        let mut ready = None;
        let mut hard_ready_fallback = None;
        let mut first_unassigned = None;
        for (i, event) in run.iter().enumerate() {
            if order_is_assigned(event) {
                continue;
            }
            if first_unassigned.is_none() {
                first_unassigned = Some(i);
            }
            if order_hard_indegree(event) == 0 {
                if hard_ready_fallback.is_none() {
                    hard_ready_fallback = Some(i);
                }
                if event.reserved[1] == 0 {
                    ready = Some(i);
                    break;
                }
            }
        }
        // The hard subgraph is input-order acyclic, so a hard-ready event
        // must exist. `first_unassigned` is only defensive termination
        // insurance for internal metadata corruption; it is unreachable
        // for the constraint set above.
        let Some(pick) = ready.or(hard_ready_fallback).or(first_unassigned) else {
            break;
        };
        let picked = run[pick];
        let picked_src = run_src[pick];
        run[pick].reserved[0] |= ORDER_ASSIGNED;
        run[pick].reserved[1] = rank as u64;

        for j in 0..len {
            if j == pick || order_is_assigned(&run[j]) {
                continue;
            }
            let candidate = run[j];
            if pick < j
                && hard_order_edge(picked, candidate, picked_src, run_src[j], generated_sources)
            {
                debug_assert!(order_hard_indegree(&run[j]) > 0);
                run[j].reserved[0] -= 1;
            }
            if fail_safe_edge(picked, candidate, picked_src, run_src[j]) {
                debug_assert!(run[j].reserved[1] > 0);
                run[j].reserved[1] -= 1;
            }
        }
    }

    // Every rank is a unique permutation target. Cycle-sort the parallel
    // event/source arrays in place; ranks travel with their events.
    let mut i = 0usize;
    while i < len {
        let target = usize::try_from(run[i].reserved[1]).unwrap_or(len);
        if target >= len {
            debug_assert!(target < len, "ordering solver rank out of range");
            i += 1;
            continue;
        }
        if target == i {
            i += 1;
        } else {
            run.swap(i, target);
            run_src.swap(i, target);
        }
    }

    // The reserve words are wire-visible opaque extension state and must
    // remain zero in the emitted events; their solver use is transient.
    for event in run.iter_mut() {
        event.reserved = [0, 0];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_core::{MidiChannel, MidiGroup, MidiKind, MidiProgram, MidiValue, NoteKey};

    fn param_event(offset: u32, value: f64) -> Event {
        Event::new(
            offset,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(value).unwrap(),
            }),
        )
    }

    fn midi_event(offset: u32, kind: MidiKind) -> Event {
        midi_event_id(MidiGroup::ZERO, 0, offset, kind)
    }

    fn midi_event_id(group: MidiGroup, channel: u8, offset: u32, kind: MidiKind) -> Event {
        Event::new(
            offset,
            EventKind::Midi(MidiEvent {
                group,
                channel: MidiChannel::new(channel).unwrap(),
                kind,
            }),
        )
    }

    fn key(v: u8) -> NoteKey {
        NoteKey::new(v).unwrap()
    }

    fn note_on(offset: u32, key_byte: u8) -> Event {
        midi_event(
            offset,
            MidiKind::NoteOn {
                key: key(key_byte),
                velocity: MidiValue::from_u7(100),
            },
        )
    }

    fn note_off(offset: u32, key_byte: u8) -> Event {
        midi_event(
            offset,
            MidiKind::NoteOff {
                key: key(key_byte),
                velocity: 0,
            },
        )
    }

    fn event_key_and_state(event: Event) -> Option<(u8, bool)> {
        match event.kind() {
            EventKind::Midi(midi) => midi
                .ledger_key()
                .zip(midi.effective_note_state())
                .map(|(id, on)| (id.key.get(), on)),
            _ => None,
        }
    }

    fn position_of(
        events: &[Event],
        sources: &[u8],
        source: u8,
        key_byte: u8,
        want_on: bool,
    ) -> usize {
        events
            .iter()
            .zip(sources.iter())
            .position(|(event, src)| {
                *src == source && event_key_and_state(*event) == Some((key_byte, want_on))
            })
            .unwrap()
    }

    #[test]
    fn sorted_bounded_list_is_accepted() {
        let events = [
            param_event(0, 0.1),
            param_event(0, 0.2), // equal offsets keep insertion order
            param_event(127, 0.3),
        ];
        let list = EventList::new(&events, 128).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list.block_frames(), 128);
        let offsets: Vec<u32> = list.iter().map(Event::frame_offset).collect();
        assert_eq!(offsets, [0, 0, 127]);
    }

    #[test]
    fn unsorted_input_is_rejected() {
        let events = [param_event(10, 0.1), param_event(5, 0.2)];
        assert_eq!(
            EventList::new(&events, 128).unwrap_err(),
            Error::InvalidValue("event_order")
        );
    }

    #[test]
    fn offsets_are_bounded_by_block_frames() {
        let at_bound = [param_event(128, 0.1)];
        assert_eq!(
            EventList::new(&at_bound, 128).unwrap_err(),
            Error::InvalidValue("event_offset")
        );
        let just_inside = [param_event(127, 0.1)];
        assert!(EventList::new(&just_inside, 128).is_ok());
    }

    #[test]
    fn zero_frame_block_flushes_only_offset_zero() {
        let due = [param_event(0, 0.1), param_event(0, 0.2)];
        let list = EventList::new(&due, 0).unwrap();
        assert_eq!(list.block_frames(), 0);
        assert_eq!(list.len(), 2);

        let future = [param_event(1, 0.1)];
        assert_eq!(
            EventList::new(&future, 0).unwrap_err(),
            Error::InvalidValue("event_offset")
        );
    }

    #[test]
    fn empty_list_and_event_reserved() {
        let list = EventList::empty(256);
        assert!(list.is_empty());
        assert_eq!(list.as_slice(), &[]);
        assert_eq!(param_event(0, 0.5).reserved(), [0; 2]);
    }

    #[test]
    fn sort_events_is_stable_and_alloc_free() {
        // Same-offset events keep their input order (stability) — the
        // distinguishable values ride on the payload.
        let mut events = [
            param_event(10, 0.1),
            param_event(5, 0.5),
            param_event(10, 0.2),
            param_event(0, 0.9),
            param_event(5, 0.6),
        ];
        let mut scratch = events;
        sort_events_by_frame_offset(&mut events, &mut scratch);
        let pairs: Vec<(u32, f64)> = events
            .iter()
            .map(|event| {
                (
                    event.frame_offset(),
                    match event.kind() {
                        EventKind::ParamValue(param) => param.value.get(),
                        _ => f64::NAN,
                    },
                )
            })
            .collect();
        assert_eq!(pairs, [(0, 0.9), (5, 0.5), (5, 0.6), (10, 0.1), (10, 0.2)]);

        let mut already_sorted = [param_event(0, 0.1), param_event(5, 0.5)];
        let mut scratch = already_sorted;
        sort_events_by_frame_offset(&mut already_sorted, &mut scratch);
        assert_eq!(already_sorted[1].frame_offset(), 5);
    }

    /// Worst-case cost is `O(n log n)`, measured — not just
    /// allocation-free: fully reversed input at the VST3 adapter bound
    /// (`MAX_BLOCK_EVENTS = 1_024`) costs `n·⌈log2 n⌉ + 2n` element
    /// copies (≈12k) where the previous insertion sort moved ≈524k.
    #[test]
    fn rt_sort_worst_case_moves_stay_n_log_n() {
        const LEN: usize = 1_024;
        let mut events = vec![param_event(0, 0.0); LEN];
        for (index, event) in events.iter_mut().enumerate() {
            *event = param_event(
                u32::try_from(LEN - index).unwrap_or(u32::MAX),
                f64::from(u32::try_from(index).unwrap_or(u32::MAX)),
            );
        }
        let mut scratch = vec![param_event(0, 0.0); LEN];
        let moves = merge_sort_events(&mut events, &mut scratch);
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].frame_offset() <= pair[1].frame_offset())
        );
        // ⌈log2 LEN⌉ passes + the initial and possible final copy.
        let passes = usize::try_from(usize::BITS - (LEN - 1).leading_zeros()).unwrap_or(usize::MAX);
        assert!(
            moves <= LEN * (passes + 2),
            "moves={moves} exceeds n·⌈log2 n⌉+2n"
        );
    }

    /// An undersized scratch is a defined fallback — the bounded
    /// in-place insertion sort — not a panic or an allocation.
    #[test]
    fn sort_events_undersized_scratch_falls_back_to_insertion() {
        let mut events = [
            param_event(10, 0.1),
            param_event(5, 0.5),
            param_event(0, 0.9),
        ];
        let mut scratch = [param_event(0, 0.0)];
        sort_events_by_frame_offset(&mut events, &mut scratch);
        assert_eq!(
            events
                .iter()
                .map(|event| event.frame_offset())
                .collect::<Vec<_>>(),
            [0, 5, 10]
        );
    }

    #[test]
    fn merge_call_events_stable_plan_before_live() {
        let plan = [param_event(32, 0.1), param_event(64, 0.2)];
        let live = [
            midi_event(
                64,
                MidiKind::ProgramChange {
                    program: MidiProgram::new(5).unwrap(),
                },
            ),
            midi_event(
                96,
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u14(0x2000),
                },
            ),
        ];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let merged = merge_call_events(&[&plan, &live], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        // plan wins the offset-64 tie.
        assert!(matches!(merged[1].kind(), EventKind::ParamValue(_)));
        assert!(matches!(merged[2].kind(), EventKind::Midi(_)));
        assert!(EventList::new(merged, 128).is_ok());
    }

    #[test]
    fn merge_call_events_note_off_priority_same_key() {
        // Live NoteOn then a cross-source release NoteOff at the same
        // offset and key: the off must be emitted first.
        let on = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let off = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let live = [on];
        let release = [off];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let merged = merge_call_events(&[&release, &live], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        assert!(matches!(
            merged[0].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));
        assert!(matches!(
            merged[1].kind(),
            EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
        ));
        // Unrelated key: order untouched.
        let on_other = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: MidiValue::from_u7(100),
            },
        );
        let live2 = [on_other, on];
        let mut scratch2 = [param_event(0, 0.0); 8];
        let mut src_scratch2 = [0u8; 8];
        let merged2 = merge_call_events(&[&live2], &mut scratch2, &mut src_scratch2)
            .unwrap()
            .events;
        assert_eq!(merged2.len(), 2);
        assert!(matches!(
            merged2[0].kind(),
            EventKind::Midi(m) if matches!(m.kind, MidiKind::NoteOn{key: k,..} if k == key(64))
        ));
    }

    #[test]
    fn merge_preserves_authored_same_source_on_off_order() {
        // A same-offset `[on, off]` pair authored inside ONE source —
        // a legitimate zero-length note — must keep its order: inverting
        // it to `[off, on]` would leave the note sounding forever.
        let on = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let off = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let live = [on, off];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let merged = merge_call_events(&[&live], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        assert!(matches!(
            merged[0].kind(),
            EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
        ));
        assert!(matches!(
            merged[1].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));
    }

    /// Independent keys are independent constraints even in the legacy
    /// all-authored merge. Moving the first live off must leave enough
    /// ordering freedom for the second live off while both source-local
    /// authored orders remain intact.
    #[test]
    fn merge_authored_two_key_offs_reach_their_cross_source_ons() {
        let off60 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let off64 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(64),
                velocity: 0,
            },
        );
        let on60 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let on64 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: MidiValue::from_u7(100),
            },
        );
        let plan = [on60, on64];
        let live = [off64, off60];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap();
        assert_eq!(src_scratch[..4], [1, 1, 0, 0]);
        assert!(matches!(
            outcome.events[0].kind(),
            EventKind::Midi(m) if m.ledger_key().is_some_and(|id| id.key == key(64))
        ));
        assert!(matches!(
            outcome.events[1].kind(),
            EventKind::Midi(m) if m.ledger_key().is_some_and(|id| id.key == key(60))
        ));
    }

    /// Legacy all-authored merging never crosses an unrelated event in
    /// the off's own source. Source order is causal for authored input;
    /// the solver therefore moves the cross-source attack behind the
    /// authored `On64 → Off60` chain rather than crossing that chain.
    #[test]
    fn merge_off_priority_does_not_cross_unrelated_authored_same_source_key() {
        let off60 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let on60 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let on64 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: MidiValue::from_u7(100),
            },
        );
        let release = [off60];
        let chase = [on60];
        let plan = [on64, off60];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome =
            merge_call_events(&[&release, &chase, &plan], &mut scratch, &mut src_scratch).unwrap();
        assert_eq!(outcome.events.len(), 4);
        assert_eq!(src_scratch[..4], [0, 2, 2, 1]);
    }

    /// Normal playback has no generated discontinuity source at all, but
    /// the constraint set is still satisfiable here: authored live order
    /// `On64 → Off60` is preserved, the off reaches the wire before the
    /// cross-source plan attack, and the plan attack therefore moves after
    /// both authored live events. This deliberate ordering is the
    /// round-4 partial-order contract, not a best-effort stable fallback.
    #[test]
    fn merge_normal_playback_satisfies_fail_safe_without_crossing_live_order() {
        let on60 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let on64 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: MidiValue::from_u7(100),
            },
        );
        let off60 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let plan = [on60];
        let live = [on64, off60];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap();
        assert_eq!(src_scratch[..3], [1, 1, 0]);
        assert!(matches!(
            outcome.events[0].kind(),
            EventKind::Midi(m) if matches!(m.kind, MidiKind::NoteOn { key: k, .. } if k == key(64))
        ));
        assert!(matches!(
            outcome.events[1].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));
        assert!(matches!(
            outcome.events[2].kind(),
            EventKind::Midi(m) if matches!(m.kind, MidiKind::NoteOn { key: k, .. } if k == key(60))
        ));
    }

    /// Round-4 satisfiable generated/authored counterexample: the
    /// generated key-60 dead pair must not block the unrelated authored
    /// key-64 attack from releasing key 60 first. The unique topological
    /// chain is `On64(A) → Off60(A) → On60(G) → Off60(G)`.
    #[test]
    fn merge_generated_authored_interleave_satisfies_fail_safe_chain() {
        let generated = [note_on(0, 60), note_off(0, 60)];
        let authored = [note_on(0, 64), note_off(0, 60)];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events_with_generated_sources(
            &[&generated, &authored],
            0b01,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(src_scratch[..4], [1, 1, 0, 0]);
        let states: Vec<(u8, bool)> = outcome
            .events
            .iter()
            .filter_map(|event| event_key_and_state(*event))
            .collect();
        assert_eq!(states, [(64, true), (60, false), (60, true), (60, false)]);
    }

    /// The genuinely cyclic generated/authored case cannot satisfy both
    /// fail-safe directions without inverting hard same-identity order.
    /// The documented fallback emits the earliest hard-ready unresolved
    /// event in stable input order; hard `On → Off` causality in both
    /// sources survives and only the backward fail-safe edge is sacrificed.
    #[test]
    fn merge_unsatisfiable_generated_authored_cycle_uses_hard_causal_stable_fallback() {
        let generated = [note_on(0, 60), note_off(0, 60)];
        let authored = [note_on(0, 60), note_off(0, 60)];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events_with_generated_sources(
            &[&generated, &authored],
            0b01,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(src_scratch[..4], [0, 0, 1, 1]);
        let states: Vec<(u8, bool)> = outcome
            .events
            .iter()
            .filter_map(|event| event_key_and_state(*event))
            .collect();
        assert_eq!(states, [(60, true), (60, false), (60, true), (60, false)]);
        assert!(
            outcome
                .events
                .iter()
                .all(|event| event.reserved() == [0, 0]),
            "solver metadata must never leak into the wire events"
        );
    }

    /// Three independent exact-off/chase-on keys remain independent even
    /// when unrelated authored attacks interleave the exact-off chain.
    /// Every cross-source off reaches the wire before its chase re-fire,
    /// while the authored plan source keeps its full causal sequence.
    #[test]
    fn merge_three_interleaved_key_exact_offs_all_reach_their_chase_ons() {
        let release = [note_off(0, 60), note_off(0, 64), note_off(0, 67)];
        let chase = [note_on(0, 60), note_on(0, 64), note_on(0, 67)];
        let plan = [
            note_off(0, 67),
            note_on(0, 70),
            note_off(0, 60),
            note_on(0, 71),
            note_off(0, 64),
        ];
        let mut scratch = [param_event(0, 0.0); 16];
        let mut src_scratch = [0u8; 16];
        let outcome = merge_call_events_with_generated_sources(
            &[&release, &chase, &plan],
            0b011,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(outcome.events.len(), 11);
        for key_byte in [60, 64, 67] {
            let release_off = position_of(outcome.events, &src_scratch, 0, key_byte, false);
            let plan_off = position_of(outcome.events, &src_scratch, 2, key_byte, false);
            let chase_on = position_of(outcome.events, &src_scratch, 1, key_byte, true);
            assert!(release_off < chase_on, "key {key_byte} release ordering");
            assert!(plan_off < chase_on, "key {key_byte} exact-off ordering");
        }
        let plan_order = [
            position_of(outcome.events, &src_scratch, 2, 67, false),
            position_of(outcome.events, &src_scratch, 2, 70, true),
            position_of(outcome.events, &src_scratch, 2, 60, false),
            position_of(outcome.events, &src_scratch, 2, 71, true),
            position_of(outcome.events, &src_scratch, 2, 64, false),
        ];
        assert!(
            plan_order.windows(2).all(|pair| pair[0] < pair[1]),
            "authored plan order must remain causal: {plan_order:?}"
        );
    }

    /// A cross-key dependency chain is satisfiable when only one side is
    /// authored: moving the unrelated generated events produces the
    /// `Off64 → On64 → Off60 → On60` chain without crossing the authored
    /// `On64 → Off60` order.
    #[test]
    fn merge_off_on_off_chain_across_keys_is_topologically_ordered() {
        let generated = [note_on(0, 60), note_off(0, 64)];
        let authored = [note_on(0, 64), note_off(0, 60)];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events_with_generated_sources(
            &[&generated, &authored],
            0b01,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(src_scratch[..4], [0, 1, 1, 0]);
        let states: Vec<(u8, bool)> = outcome
            .events
            .iter()
            .filter_map(|event| event_key_and_state(*event))
            .collect();
        assert_eq!(states, [(64, false), (64, true), (60, false), (60, true)]);
    }

    /// When the re-fired attack is generated, the ordering degree of
    /// freedom moves that generated event instead of crossing authored
    /// plan order. The unrelated authored `On64` stays before the
    /// authored exact `Off60`, and that off still lands before the
    /// chased survivor.
    #[test]
    fn merge_generated_chase_moves_after_exact_off_without_crossing_plan_order() {
        let off60 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let on60 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let on64 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: MidiValue::from_u7(100),
            },
        );
        let release = [off60];
        let chase = [on60];
        let plan = [on64, off60];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events_with_generated_sources(
            &[&release, &chase, &plan],
            0b011,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(src_scratch[..4], [0, 2, 2, 1]);
        assert!(matches!(
            outcome.events[3].kind(),
            EventKind::Midi(m) if matches!(m.kind, MidiKind::NoteOn { key: k, .. } if k == key(60))
        ));
    }

    /// A generated dead-pair retrigger is jointly satisfiable: the
    /// authored exact `On → Off` pair keeps its causal order and the
    /// chased survivor moves after that pair instead of forcing the
    /// authored off across it.
    #[test]
    fn merge_generated_chase_after_authored_dead_pair_is_satisfiable() {
        let off60 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let on60 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let release = [off60];
        let chase = [on60];
        let plan = [on60, off60];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events_with_generated_sources(
            &[&release, &chase, &plan],
            0b011,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(outcome.events.len(), 4);
        assert_eq!(src_scratch[..4], [0, 2, 2, 1]);
    }

    /// Two colliding keys are independent constraints: moving the
    /// generated `On64` for the exact `Off64` must not block the
    /// generated `On60` from moving after the exact `Off60`.
    #[test]
    fn merge_generated_two_key_exact_offs_reach_their_chase_ons() {
        let off60 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let off64 = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(64),
                velocity: 0,
            },
        );
        let on60 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let on64 = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(64),
                velocity: MidiValue::from_u7(100),
            },
        );
        let release = [off60, off64];
        let chase = [on60, on64];
        let plan = [off64, off60];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome = merge_call_events_with_generated_sources(
            &[&release, &chase, &plan],
            0b011,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        assert_eq!(outcome.events.len(), 6);
        let position = |source: u8, key_byte: u8, want_on: bool| {
            outcome
                .events
                .iter()
                .zip(src_scratch.iter())
                .position(|(event, src)| {
                    *src == source
                        && matches!(
                            event.kind(),
                            EventKind::Midi(m)
                                if m.ledger_key().is_some_and(|id| id.key.get() == key_byte)
                                    && (want_on && event_is_note_on(*event)
                                        || !want_on && event_is_note_off(*event))
                        )
                })
                .unwrap()
        };
        let plan_off64 = position(2, 64, false);
        let plan_off60 = position(2, 60, false);
        let chase_on64 = position(1, 64, true);
        let chase_on60 = position(1, 60, true);
        assert!(plan_off64 < chase_on64);
        assert!(plan_off60 < chase_on60);
        assert!(
            plan_off64 < plan_off60,
            "exact-plan authored order is preserved"
        );
    }

    #[test]
    fn merge_off_priority_still_normalizes_cross_source() {
        // On from an earlier source, off from a later source at the
        // same offset/key — the convention still lifts the off before
        // the on.
        let on = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let off = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let plan = [on];
        let live = [off];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let merged = merge_call_events(&[&plan, &live], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        assert!(matches!(
            merged[0].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));
        assert!(matches!(
            merged[1].kind(),
            EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
        ));
    }

    /// Issue #317 (e): the priority convention is scoped to the full
    /// [`NoteIdentity`] — a same-`(group, channel, key)` match across
    /// sources lifts the off, but a different `group` or `channel`
    /// addresses a *different* note and must not reorder. `note_id`
    /// cannot be exercised here: no note on/off [`MidiKind`] variant
    /// carries one, so every live identity has `note_id = None`.
    #[test]
    fn merge_off_priority_scoped_to_note_identity() {
        let on_kind = || MidiKind::NoteOn {
            key: key(60),
            velocity: MidiValue::from_u7(100),
        };
        let off_kind = || MidiKind::NoteOff {
            key: key(60),
            velocity: 0,
        };
        let g1 = MidiGroup::new(1).unwrap();

        // Same key, different group: no collision — stable merge order
        // keeps the plan's on ahead of the release's off.
        let on_g1 = [midi_event_id(g1, 0, 0, on_kind())];
        let off_g0 = [midi_event_id(MidiGroup::ZERO, 0, 0, off_kind())];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let merged = merge_call_events(&[&on_g1, &off_g0], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        assert!(matches!(
            merged[0].kind(),
            EventKind::Midi(m) if m.group == g1
        ));
        assert!(matches!(
            merged[1].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));

        // Same group+key, different channel: same result.
        let on_ch1 = [midi_event_id(MidiGroup::ZERO, 1, 0, on_kind())];
        let off_ch0 = [midi_event_id(MidiGroup::ZERO, 0, 0, off_kind())];
        let merged = merge_call_events(&[&on_ch1, &off_ch0], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        assert!(matches!(
            merged[0].kind(),
            EventKind::Midi(m) if m.channel.get() == 1
        ));
        assert!(matches!(
            merged[1].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));

        // Full identity match across sources: the off is lifted
        // before the on — the D9-generalized key did not regress.
        let on_g1_ch1 = [midi_event_id(g1, 1, 0, on_kind())];
        let off_g1_ch1 = [midi_event_id(g1, 1, 0, off_kind())];
        let merged = merge_call_events(&[&on_g1_ch1, &off_g1_ch1], &mut scratch, &mut src_scratch)
            .unwrap()
            .events;
        assert!(matches!(
            merged[0].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));
        assert!(matches!(
            merged[1].kind(),
            EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
        ));
    }

    /// V9 contract: an over-budget merge degrades to defined
    /// truncation — the stable-merge prefix that fits the scratch is
    /// delivered and `truncated` reports the shortfall. The smaller
    /// of the two scratches bounds the output.
    #[test]
    fn merge_call_events_truncates_to_scratch_and_reports() {
        let a = [param_event(0, 0.1), param_event(8, 0.2)];
        let b = [param_event(4, 0.3), param_event(12, 0.4)];
        let mut scratch = [param_event(0, 0.0); 2];
        let mut src = [0u8; 2];
        let outcome = merge_call_events(&[&a, &b], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.truncated, 2);
        let offs: Vec<u32> = outcome.events.iter().map(|e| e.frame_offset()).collect();
        // Stable merge order: 0 (src 0), 4 (src 1), 8, 12 — first two kept.
        assert_eq!(offs, [0, 4]);
        assert_eq!(src[..2], [0, 1]);
        // A fitting merge reports zero truncation.
        let mut big = [param_event(0, 0.0); 8];
        let mut big_src = [0u8; 8];
        let outcome = merge_call_events(&[&a, &b], &mut big, &mut big_src).unwrap();
        assert_eq!(outcome.events.len(), 4);
        assert_eq!(outcome.truncated, 0);
    }

    /// The effective capacity is `min(scratch, src_scratch)` — an
    /// undersized provenance scratch truncates just like the event
    /// scratch does.
    #[test]
    fn merge_call_events_truncation_uses_min_scratch() {
        let a = [
            param_event(0, 0.1),
            param_event(2, 0.2),
            param_event(4, 0.3),
        ];
        let b = [
            param_event(1, 0.4),
            param_event(3, 0.5),
            param_event(5, 0.6),
        ];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src = [0u8; 3];
        let outcome = merge_call_events(&[&a, &b], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.events.len(), 3);
        assert_eq!(outcome.truncated, 3);
        let offs: Vec<u32> = outcome.events.iter().map(|e| e.frame_offset()).collect();
        assert_eq!(offs, [0, 1, 2]);
    }

    /// Zero capacity is a defined empty delivery — every merged event
    /// is reported truncated, nothing panics.
    #[test]
    fn merge_call_events_zero_capacity_truncates_all() {
        let a = [param_event(0, 0.1)];
        let mut scratch: [Event; 0] = [];
        let mut src: [u8; 0] = [];
        let outcome = merge_call_events(&[&a], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.events.len(), 0);
        assert_eq!(outcome.truncated, 1);
    }

    /// Truncation keeps the merge prefix *before* note-off priority:
    /// a colliding off that would win priority is itself truncated
    /// when it falls outside the retained window.
    #[test]
    fn merge_call_events_truncation_precedes_note_off_priority() {
        let on = midi_event(
            0,
            MidiKind::NoteOn {
                key: key(60),
                velocity: MidiValue::from_u7(100),
            },
        );
        let off = midi_event(
            0,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        );
        let plan = [on];
        let live = [off];
        let mut scratch = [param_event(0, 0.0); 1];
        let mut src = [0u8; 1];
        let outcome = merge_call_events(&[&plan, &live], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.truncated, 1);
        // The earlier source wins the offset tie, so the note-on is
        // the retained prefix — the off is truncated, not reordered in.
        assert!(matches!(
            outcome.events[0].kind(),
            EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
        ));
    }

    #[test]
    fn merge_call_events_rejects_too_many_sources() {
        let one = [param_event(0, 0.1)];
        let sources = [&one[..]; 9];
        let mut big = [param_event(0, 0.0); 16];
        let mut big_src = [0u8; 16];
        assert!(matches!(
            merge_call_events(&sources, &mut big, &mut big_src),
            Err(MergeError::TooManySources { count: 9 })
        ));
    }

    /// Manual worst-case timing probe for the bridge's largest bounded
    /// merge run. The node sizes its union scratch to `5_152` events for
    /// the default transport budget (`2·256 plan/live + 2·128
    /// evict/release + 256 chase + 32 chunk priming + 4096 chunks`);
    /// filling seven sources at one offset therefore exercises the
    /// solver's full `O(run²)` bound rather than a tiny no-alloc smoke
    /// input. This is ignored in normal lanes because wall time is
    /// evidence, not a portable pass/fail oracle.
    #[test]
    #[ignore = "manual worst-case timing evidence probe"]
    fn merge_solver_maximum_node_run_timing_probe() {
        const SOURCE_COUNT: usize = 7;
        const EVENTS_PER_SOURCE: usize = 736; // 7 × 736 = 5_152.
        const TOTAL: usize = SOURCE_COUNT * EVENTS_PER_SOURCE;

        let mut owned: Vec<Vec<Event>> = Vec::new();
        for source in 0..SOURCE_COUNT {
            let mut events = Vec::new();
            for index in 0..EVENTS_PER_SOURCE {
                events.push(if (source + index) % 2 == 0 {
                    note_on(0, 60)
                } else {
                    note_off(0, 60)
                });
            }
            owned.push(events);
        }
        let sources = [
            &owned[0][..],
            &owned[1][..],
            &owned[2][..],
            &owned[3][..],
            &owned[4][..],
            &owned[5][..],
            &owned[6][..],
        ];
        let mut scratch = vec![param_event(0, 0.0); TOTAL];
        let mut src_scratch = vec![0u8; TOTAL];
        let started = std::time::Instant::now();
        let outcome = merge_call_events_with_generated_sources(
            &sources,
            0b111,
            &mut scratch,
            &mut src_scratch,
        )
        .unwrap();
        let elapsed = started.elapsed();
        assert_eq!(outcome.events.len(), TOTAL);
        assert_eq!(outcome.truncated, 0);
        assert!(
            outcome
                .events
                .iter()
                .all(|event| event.reserved() == [0, 0])
        );
        println!(
            "merge_solver_maximum_node_run events={TOTAL} elapsed_micros={}",
            elapsed.as_micros()
        );
    }

    /// RT contract: merge is bounded copy/compare work — no allocation,
    /// including the defined-truncation path.
    #[test]
    fn rt_merge_call_events_no_alloc() {
        let plan = [param_event(32, 0.1), param_event(64, 0.2)];
        let live = [midi_event(
            64,
            MidiKind::NoteOff {
                key: key(60),
                velocity: 0,
            },
        )];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            core::hint::black_box(
                merge_call_events(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap(),
            )
        });
        // Over-budget scratch truncates inside the same bounded loop.
        let mut small = [param_event(0, 0.0); 2];
        let mut small_src = [0u8; 2];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let outcome = merge_call_events(&[&plan, &live], &mut small, &mut small_src).unwrap();
            assert_eq!(outcome.truncated, 1);
            core::hint::black_box(outcome.events)
        });
    }
}
