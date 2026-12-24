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
//! - **ABI ordering boundary** — the neutral list/merge preserves
//!   cross-type authored order. CLAP has a unified input event list,
//!   but VST3 sends automation through independent parameter queues
//!   and notes/MIDI through an event list. VST3 cannot transmit the
//!   relative order of events in different channels at the same
//!   frame offset. A plugin chooses its own tie policy; callers
//!   requiring cross-channel causality must schedule distinct sample
//!   offsets where possible, or select a backend that carries it.
//! - **Process status / tail** — the neutral [`ProcessResult`] mapping
//!   lives in [`crate::processor`]; adapters translate it to each
//!   standard's own status codes.
//!
//! [`MediaTime`]: ruviform_media_core::MediaTime

use ruviform_media_core::{Error, MidiEvent, Result};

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

/// Maximum same-offset run the ordering solver will reorder. Longer
/// runs remain in stable input order without constraint solving and are
/// reported as [`MergeOutcome::ordering_overflow`]. The bound is
/// `4 × NOTE_LEDGER_CAPACITY`, enough for four full 128-key note
/// cohorts at one frame while keeping the nonlinear part of ordering
/// small and fixed in the audio callback. This is a deadline budget,
/// not a semantic assumption that authored input cannot exceed it:
/// longer runs use the typed stable-order overflow described below.
/// Linear merge work is still bounded by the caller's event scratch.
pub const MAX_SOLVED_SAME_OFFSET_RUN: usize = 512;

/// Required `u16` words in the explicit ordering scratch passed to
/// [`merge_call_events`]. The scratch is fixed-size because the solver
/// itself is capped by [`MAX_SOLVED_SAME_OFFSET_RUN`]; allocate it once
/// outside the RT callback and reuse it. At the current bound this is
/// 49,664 `u16` words (99,328 bytes), dominated by the direct MIDI
/// group/channel/key collision table. The merge initializes every word
/// it uses and never stores solver metadata in [`Event::reserved`].
pub const MERGE_ORDER_SCRATCH_U16_LEN: usize = crate::merge_order::NOTE_KEY_DOMAIN_LEN
    + crate::merge_order::ORDER_SINGLE_ARRAY_WORDS
    + crate::merge_order::ORDER_GROUP_ARRAY_WORDS
    + crate::merge_order::ORDER_EDGE_ARRAY_WORDS;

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
    /// The requested pitch-chase ordering roles are outside the source
    /// range, aliased, or inconsistent with generated/authored provenance.
    InvalidPitchChaseSources,
    /// The explicit ordering scratch is smaller than
    /// [`MERGE_ORDER_SCRATCH_U16_LEN`].
    OrderScratchTooSmall {
        /// Required `u16` words.
        required: usize,
        /// Supplied `u16` words.
        supplied: usize,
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
            Self::InvalidPitchChaseSources => f.write_str(
                "pitch-chase merge requires distinct generated chase and authored plan sources",
            ),
            Self::OrderScratchTooSmall { required, supplied } => {
                write!(
                    f,
                    "event merge ordering scratch has {supplied} u16 words, needs {required}"
                )
            }
        }
    }
}

impl core::error::Error for MergeError {}

/// The defined result of [`merge_call_events`]: the retained merged
/// events plus typed truncation/ordering-degradation counts.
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
    /// How many events belong to same-offset runs that exceeded
    /// [`MAX_SOLVED_SAME_OFFSET_RUN`] and therefore remained in stable
    /// input order without constraint solving. Overflow is degraded
    /// ordering, never event loss.
    pub ordering_overflow: usize,
    /// How many cross-source note-off-before-note-on fail-safe edges
    /// were sacrificed by the documented cycle fallback. Hard causal
    /// edges are never sacrificed.
    pub fail_safe_sacrificed: usize,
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
/// same-offset ordering solver.
///
/// ## Same-offset ordering constraints
///
/// Within a same-offset run, ordering is decided by a deterministic
/// topological solver over these explicit constraint classes:
///
/// 1. same-source authored order, a hard causal constraint for every
///    event including unrelated keys in the neutral representation
///    (not a guarantee that a split-queue ABI such as VST3 can
///    communicate those cross-type ties);
/// 2. same-identity note-state order inside a generated source, also
///    hard so a synthesized attack/release pair cannot invert;
/// 3. cross-source same-identity note-off-before-note-on fail-safe
///    edges; and
/// 4. same-target parameter/control precedence edges. An earlier
///    source's value is ordered before the later source's value, so
///    the wire's last-wins semantics preserve the caller's source
///    precedence even when note constraints reorder the run.
///
/// The tie-break among unconstrained ready events is the stable merge
/// input order — fixed source order, then each source's sequence order.
/// Runs with no generated events and no cross-source same-identity
/// off/on candidate already satisfy every constraint in stable input
/// order and bypass the solver in linear time; ordinary plan/live
/// playback therefore stays linear. Velocity-zero Note-Ons count as
/// note-offs per the MIDI 1.0 running-status convention.
///
/// In this entry point, hard edges always point forward in input order,
/// but fail-safe edges can close a cycle with them (notably degenerate generated/authored
/// same-identity retrigger pairs). The defined cycle resolution emits
/// the earliest hard-ready unresolved event in stable input order and
/// resumes topological solving: only the fail-safe edges still blocking
/// that event are sacrificed, never hard authored, generated
/// same-identity, or parameter/control precedence causality. The number
/// of sacrificed fail-safe edges is reported as
/// [`MergeOutcome::fail_safe_sacrificed`]. Independent keys are
/// independent edges in the solver; there is no key-insensitive move
/// frontier.
///
/// `scratch` and `src_scratch` bound the merge output: at most
/// `min(scratch.len(), src_scratch.len())` events are retained before
/// the same-offset solver bound. The retained set is the stable
/// pre-constraint merge prefix; same-offset constraint solving then
/// reorders that retained window in place. When the merged count
/// exceeds capacity the merge **truncates** instead of failing:
/// [`MergeOutcome::truncated`] reports the shortfall so the loss is
/// observable, never silent. `src_scratch` receives each emitted
/// event's source index (transient provenance used by the collision
/// pass) for the retained window only.
///
/// A same-offset retained run longer than
/// [`MAX_SOLVED_SAME_OFFSET_RUN`] does not enter the nonlinear solver.
/// It is delivered in stable input order instead — degraded ordering,
/// never event loss — and every event in such a run is counted in
/// [`MergeOutcome::ordering_overflow`]. Runs with no generated events
/// and no cross-source note collision remain untouched regardless of
/// length because stable input order already satisfies their constraints.
/// Fast-path detection is linear in the run. Constrained runs build
/// hard authored/generated/precedence chains plus only the actual
/// cross-source same-identity fail-safe edges; grouping/sorting and
/// heap traversal are bounded by the fixed run cap and scale with
/// participants plus actual edges, never with dense all-pairs scans of
/// unrelated events.
///
/// `order_scratch` is explicit solver workspace indexed by output
/// position plus fixed note-key lookup tables. It must contain at least
/// [`MERGE_ORDER_SCRATCH_U16_LEN`] `u16` words and is normally allocated
/// once beside the event scratch. Solver metadata never uses
/// [`Event::reserved`].
///
/// **RT contract:** RT-suitable — `O(total · k)` stable-merge work
/// plus sparse keyed constraint solving only for constrained same-offset
/// runs, capped by [`MAX_SOLVED_SAME_OFFSET_RUN`]; no allocation. The
/// solver uses sorted key/target groups and linked successor chains
/// rather than dense all-pairs scans.
///
/// # Examples
///
/// ```
/// use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};
/// use ruviform_plugin_core::{
///     MERGE_ORDER_SCRATCH_U16_LEN, merge_call_events, Event, EventKind, ParamEvent,
///     ParamId, ParamValue,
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
/// let mut order_scratch = [0u16; MERGE_ORDER_SCRATCH_U16_LEN];
/// let outcome = merge_call_events(
///     &[&plan, &live],
///     &mut scratch,
///     &mut src_scratch,
///     &mut order_scratch,
/// )
/// .unwrap();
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
    order_scratch: &mut [u16],
) -> core::result::Result<MergeOutcome<'a>, MergeError> {
    merge_call_events_with_generated_sources(sources, 0, scratch, src_scratch, order_scratch)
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
    order_scratch: &mut [u16],
) -> core::result::Result<MergeOutcome<'a>, MergeError> {
    merge_ordered_sources(
        sources,
        crate::merge_order::SourceOrder {
            generated: generated_sources,
            pitch_chase: None,
        },
        scratch,
        src_scratch,
        order_scratch,
    )
}

/// Identifies the two sources that meet at a transport discontinuity.
/// Only the caller's generated re-fires can move; ordinary plan events
/// always retain their authored order.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PitchChaseSources {
    /// Index of the generated chase stream, marked in `generated_sources`.
    pub chase: usize,
    /// Index of the scheduled plan stream, not marked as generated.
    pub plan: usize,
}

/// Merges call events with the shared, transport-specific pitch constraint:
/// a generated chase Note On follows the last ordinary Pitch Bend at the
/// same offset and same MIDI group/channel. Every authored event (including
/// all bends and note commands in that source) retains its sequence and is
/// delivered only once. Other channels, controller kinds, and normal
/// playback keep [`merge_call_events_with_generated_sources`] semantics.
///
/// A bend at the landing frame belongs to the normal plan window, not an
/// extra chased copy. The solver gives its edge to the generated attack
/// hard priority. It can point backwards in the stable merge input, but
/// only into a generated note-state chain, which has no hard edge out to
/// the authored/parameter-control chains. The same scratch, solver caps,
/// and observable degradation on overflow apply; no RT allocation.
///
/// # Errors
/// Same as [`merge_call_events`], or [`MergeError::InvalidPitchChaseSources`]
/// if the two roles are aliased, absent, or have the wrong provenance.
pub fn merge_call_events_with_pitch_chase<'a>(
    sources: &[&[Event]],
    generated_sources: u32,
    pitch_chase: PitchChaseSources,
    scratch: &'a mut [Event],
    src_scratch: &mut [u8],
    order_scratch: &mut [u16],
) -> core::result::Result<MergeOutcome<'a>, MergeError> {
    merge_ordered_sources(
        sources,
        crate::merge_order::SourceOrder {
            generated: generated_sources,
            pitch_chase: Some(pitch_chase),
        },
        scratch,
        src_scratch,
        order_scratch,
    )
}

fn merge_ordered_sources<'a>(
    sources: &[&[Event]],
    order: crate::merge_order::SourceOrder,
    scratch: &'a mut [Event],
    src_scratch: &mut [u8],
    order_scratch: &mut [u16],
) -> core::result::Result<MergeOutcome<'a>, MergeError> {
    if sources.len() > MAX_MERGE_SOURCES {
        return Err(MergeError::TooManySources {
            count: sources.len(),
        });
    }
    if let Some(pitch) = order.pitch_chase
        && (pitch.chase >= sources.len()
            || pitch.plan >= sources.len()
            || order.generated & (1 << pitch.chase) == 0
            || order.generated & (1 << pitch.plan) != 0)
    {
        return Err(MergeError::InvalidPitchChaseSources);
    }
    if order_scratch.len() < MERGE_ORDER_SCRATCH_U16_LEN {
        return Err(MergeError::OrderScratchTooSmall {
            required: MERGE_ORDER_SCRATCH_U16_LEN,
            supplied: order_scratch.len(),
        });
    }
    let needed: usize = sources.iter().map(|s| s.len()).sum();
    // Defined truncation: emit the stable-merge prefix that fits the
    // smaller scratch; the shortfall is reported on the outcome.
    let capacity = scratch.len().min(src_scratch.len());
    let emitted = needed.min(capacity);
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
        scratch[w] = sources[s][heads[s]];
        src_scratch[w] = u8::try_from(s).unwrap_or_default();
        heads[s] += 1;
        w += 1;
    }
    debug_assert_eq!(w, emitted);
    let out = &mut scratch[..emitted];
    let out_src = &mut src_scratch[..emitted];
    let (fail_safe_sacrificed, ordering_overflow) = crate::merge_order::apply_note_off_priority(
        out,
        out_src,
        order,
        sources.len(),
        order_scratch,
    );
    Ok(MergeOutcome {
        events: out,
        truncated: needed - emitted,
        ordering_overflow,
        fail_safe_sacrificed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn merge_call_events_for_test<'a>(
        sources: &[&[Event]],
        scratch: &'a mut [Event],
        src_scratch: &mut [u8],
    ) -> core::result::Result<MergeOutcome<'a>, MergeError> {
        let mut order_scratch = vec![0u16; MERGE_ORDER_SCRATCH_U16_LEN];
        merge_call_events(sources, scratch, src_scratch, &mut order_scratch)
    }

    fn merge_call_events_with_generated_sources_for_test<'a>(
        sources: &[&[Event]],
        generated_sources: u32,
        scratch: &'a mut [Event],
        src_scratch: &mut [u8],
    ) -> core::result::Result<MergeOutcome<'a>, MergeError> {
        let mut order_scratch = vec![0u16; MERGE_ORDER_SCRATCH_U16_LEN];
        merge_call_events_with_generated_sources(
            sources,
            generated_sources,
            scratch,
            src_scratch,
            &mut order_scratch,
        )
    }
    use ruviform_media_core::{MidiChannel, MidiGroup, MidiKind, MidiProgram, MidiValue, NoteKey};

    #[test]
    fn pitch_chase_requires_distinct_authored_and_generated_sources() {
        let event = param_event(0, 0.5);
        let sources: [&[Event]; 2] = [&[event], &[event]];
        let mut scratch = [event; 2];
        let mut source_scratch = [0; 2];
        let mut order_scratch = vec![0; MERGE_ORDER_SCRATCH_U16_LEN];
        for roles in [
            PitchChaseSources { chase: 0, plan: 0 },
            PitchChaseSources { chase: 1, plan: 0 },
            PitchChaseSources { chase: 2, plan: 1 },
            PitchChaseSources { chase: 0, plan: 2 },
        ] {
            assert!(matches!(
                merge_call_events_with_pitch_chase(
                    &sources,
                    0b01,
                    roles,
                    &mut scratch,
                    &mut source_scratch,
                    &mut order_scratch,
                ),
                Err(MergeError::InvalidPitchChaseSources)
            ));
        }
    }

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
        let passes = usize::try_from((LEN - 1).bit_width()).unwrap_or(usize::MAX);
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
        let merged = merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src_scratch)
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
        let merged = merge_call_events_for_test(&[&release, &live], &mut scratch, &mut src_scratch)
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
        let merged2 = merge_call_events_for_test(&[&live2], &mut scratch2, &mut src_scratch2)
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
        let merged = merge_call_events_for_test(&[&live], &mut scratch, &mut src_scratch)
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
        let outcome =
            merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap();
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
            merge_call_events_for_test(&[&release, &chase, &plan], &mut scratch, &mut src_scratch)
                .unwrap();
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
        let outcome =
            merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap();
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        assert_eq!(outcome.fail_safe_sacrificed, 1);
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        let outcome = merge_call_events_with_generated_sources_for_test(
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
        let merged = merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src_scratch)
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
        let merged = merge_call_events_for_test(&[&on_g1, &off_g0], &mut scratch, &mut src_scratch)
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
        let merged =
            merge_call_events_for_test(&[&on_ch1, &off_ch0], &mut scratch, &mut src_scratch)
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
        let merged =
            merge_call_events_for_test(&[&on_g1_ch1, &off_g1_ch1], &mut scratch, &mut src_scratch)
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

    /// Exact round-5 precedence counterexample: a same-target chunk
    /// parameter must remain after the plan parameter even though the
    /// plan parameter is hard-blocked behind its same-source note-on.
    /// Source order is plan, chunk, live; last-wins therefore resolves
    /// to the chunk value without reversing note fail-safe ordering.
    #[test]
    fn merge_same_target_parameter_precedence_survives_note_constraints() {
        let plan = [note_on(0, 60), param_event(0, 0.0)];
        let chunk = [param_event(0, 1.0)];
        let live = [note_off(0, 60)];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome =
            merge_call_events_for_test(&[&plan, &chunk, &live], &mut scratch, &mut src_scratch)
                .unwrap();
        assert_eq!(outcome.events.len(), 4);
        assert_eq!(src_scratch[..4], [2, 0, 0, 1]);
        let param_sources: Vec<u8> = outcome
            .events
            .iter()
            .zip(src_scratch.iter())
            .filter_map(|(event, source)| {
                matches!(event.kind(), EventKind::ParamValue(_)).then_some(*source)
            })
            .collect();
        assert_eq!(
            param_sources,
            [0, 1],
            "plan value must reach the wire before the chunk value"
        );
        assert_eq!(outcome.fail_safe_sacrificed, 0);
    }

    /// The all-authored dead-pair cycle has both fail-safe directions
    /// across plan/live. It is genuinely unsatisfiable even with no
    /// generated source; the documented fallback keeps hard authored
    /// causality and reports the sacrificed fail-safe edge.
    #[test]
    fn merge_unsatisfiable_all_authored_cycle_uses_stable_fallback_and_reports() {
        let plan = [note_on(0, 60), note_off(0, 60)];
        let live = [note_on(0, 60), note_off(0, 60)];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let outcome =
            merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src_scratch).unwrap();
        assert_eq!(src_scratch[..4], [0, 0, 1, 1]);
        let states: Vec<(u8, bool)> = outcome
            .events
            .iter()
            .filter_map(|event| event_key_and_state(*event))
            .collect();
        assert_eq!(states, [(60, true), (60, false), (60, true), (60, false)]);
        assert_eq!(outcome.fail_safe_sacrificed, 1);
    }

    /// Oversized normal-playback runs still pass through untouched:
    /// with no generated events and no note collision candidates the
    /// fast path is linear and the solver bound does not drop events.
    #[test]
    fn merge_same_offset_fast_path_is_untouched_beyond_solver_bound() {
        let source: Vec<Event> = (0..MAX_SOLVED_SAME_OFFSET_RUN + 2)
            .map(|_| param_event(0, 0.1))
            .chain(core::iter::once(param_event(9, 0.2)))
            .collect();
        let mut scratch = vec![param_event(0, 0.0); source.len()];
        let mut src = vec![0u8; source.len()];
        let outcome = merge_call_events_for_test(&[&source], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.events.len(), source.len());
        assert_eq!(outcome.truncated, 0);
        assert_eq!(outcome.ordering_overflow, 0);
        assert_eq!(outcome.events.last().unwrap().frame_offset(), 9);
    }

    /// Collision detection itself remains linear beyond the solver
    /// bound even when an oversized fast-path run contains more distinct
    /// note identities than the solver cap. All events here are Note
    /// Ons, so there is no off/on collision and no solver overflow.
    #[test]
    fn merge_oversized_fast_path_scans_distinct_note_identities() {
        let total = MAX_SOLVED_SAME_OFFSET_RUN + 2;
        let distinct_note_on = |index: usize| {
            midi_event_id(
                MidiGroup::ZERO,
                u8::try_from(index % 16).unwrap(),
                0,
                MidiKind::NoteOn {
                    key: key(u8::try_from((index / 16) % 128).unwrap()),
                    velocity: MidiValue::from_u7(100),
                },
            )
        };
        let split = total / 2;
        let plan: Vec<Event> = (0..split).map(distinct_note_on).collect();
        let live: Vec<Event> = (split..total).map(distinct_note_on).collect();
        let mut scratch = vec![param_event(0, 0.0); total];
        let mut src = vec![0u8; total];
        let outcome = merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.events.len(), total);
        assert_eq!(outcome.ordering_overflow, 0);
        assert!(outcome.events.iter().all(|event| {
            matches!(
                event.kind(),
                EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
            )
        }));
    }

    /// An oversized constrained run uses the documented stable-order
    /// overflow fallback. No event is dropped; the count exposes that
    /// note fail-safe and parameter-precedence solving did not run.
    #[test]
    fn merge_oversized_constrained_run_overflows_to_stable_order() {
        let mut plan = vec![note_on(0, 60)];
        plan.extend((0..MAX_SOLVED_SAME_OFFSET_RUN).map(|_| param_event(0, 0.1)));
        let live = [note_off(0, 60)];
        let total = plan.len() + live.len();
        let mut scratch = vec![param_event(0, 0.0); total];
        let mut src = vec![0u8; total];
        let outcome = merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.events.len(), total);
        assert_eq!(outcome.ordering_overflow, total);
        assert_eq!(outcome.truncated, 0);
        assert_eq!(
            src[..total],
            vec![0u8; plan.len()]
                .into_iter()
                .chain([1u8])
                .collect::<Vec<_>>()[..]
        );
        assert!(matches!(
            outcome.events[0].kind(),
            EventKind::Midi(m) if matches!(m.effective_note_state(), Some(true))
        ));
        assert!(matches!(
            outcome.events[total - 1].kind(),
            EventKind::Midi(m) if m.is_note_off()
        ));
    }

    /// An undersized explicit solver scratch is a typed API rejection,
    /// never a partial or silently unordered merge.
    #[test]
    fn merge_call_events_rejects_undersized_order_scratch() {
        let one = [param_event(0, 0.1)];
        let mut out = [param_event(0, 0.0); 1];
        let mut src = [0u8; 1];
        let mut order = [0u16; 1];
        assert!(matches!(
            merge_call_events(&[&one], &mut out, &mut src, &mut order),
            Err(MergeError::OrderScratchTooSmall {
                required: MERGE_ORDER_SCRATCH_U16_LEN,
                supplied: 1,
            })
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
        let outcome = merge_call_events_for_test(&[&a, &b], &mut scratch, &mut src).unwrap();
        assert_eq!(outcome.truncated, 2);
        let offs: Vec<u32> = outcome.events.iter().map(|e| e.frame_offset()).collect();
        // Stable merge order: 0 (src 0), 4 (src 1), 8, 12 — first two kept.
        assert_eq!(offs, [0, 4]);
        assert_eq!(src[..2], [0, 1]);
        // A fitting merge reports zero truncation.
        let mut big = [param_event(0, 0.0); 8];
        let mut big_src = [0u8; 8];
        let outcome = merge_call_events_for_test(&[&a, &b], &mut big, &mut big_src).unwrap();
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
        let outcome = merge_call_events_for_test(&[&a, &b], &mut scratch, &mut src).unwrap();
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
        let outcome = merge_call_events_for_test(&[&a], &mut scratch, &mut src).unwrap();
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
        let outcome = merge_call_events_for_test(&[&plan, &live], &mut scratch, &mut src).unwrap();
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
            merge_call_events_for_test(&sources, &mut big, &mut big_src),
            Err(MergeError::TooManySources { count: 9 })
        ));
    }

    /// Manual timing probe for the bridge's bounded merge shapes. It
    /// measures (1) the densest solver run admitted by the hard
    /// same-offset bound, (2) the largest same-offset fast-path run, and
    /// (3) the node's full default union capacity when offsets are
    /// distributed. The printed microseconds are evidence, not a
    /// portable pass/fail oracle, so this remains ignored in normal lanes.
    #[test]
    #[ignore = "manual worst-case timing evidence probe"]
    fn merge_solver_deadline_timing_probe() {
        const SOURCE_COUNT: usize = 7;
        const NODE_UNION_EVENTS: usize = 6_688;
        const ITERATIONS: u32 = 200;

        fn interleaved_sources(total: usize, event_at: impl Fn(usize) -> Event) -> Vec<Vec<Event>> {
            let mut owned = vec![Vec::new(); SOURCE_COUNT];
            for index in 0..total {
                owned[index % SOURCE_COUNT].push(event_at(index));
            }
            owned
        }

        fn measure(name: &str, owned: &[Vec<Event>], generated_sources: u32, expected_len: usize) {
            let sources: Vec<&[Event]> = owned.iter().map(Vec::as_slice).collect();
            let total: usize = owned.iter().map(Vec::len).sum();
            let mut scratch = vec![param_event(0, 0.0); total];
            let mut src_scratch = vec![0u8; total];
            let mut order_scratch = vec![0u16; MERGE_ORDER_SCRATCH_U16_LEN];
            for _ in 0..8 {
                let outcome = merge_call_events_with_generated_sources(
                    &sources,
                    generated_sources,
                    &mut scratch,
                    &mut src_scratch,
                    &mut order_scratch,
                )
                .unwrap();
                core::hint::black_box(outcome.events.len());
            }
            let started = std::time::Instant::now();
            for _ in 0..ITERATIONS {
                let outcome = merge_call_events_with_generated_sources(
                    &sources,
                    generated_sources,
                    &mut scratch,
                    &mut src_scratch,
                    &mut order_scratch,
                )
                .unwrap();
                core::hint::black_box(outcome.events.len());
            }
            let elapsed = started.elapsed();
            let average_micros = elapsed.as_secs_f64() * 1_000_000.0 / f64::from(ITERATIONS);
            let outcome = merge_call_events_with_generated_sources(
                &sources,
                generated_sources,
                &mut scratch,
                &mut src_scratch,
                &mut order_scratch,
            )
            .unwrap();
            assert_eq!(outcome.events.len(), expected_len);
            assert!(
                outcome
                    .events
                    .iter()
                    .all(|event| event.reserved() == [0, 0])
            );
            let budget_128 = 128.0 * 1_000_000.0 / 48_000.0;
            let budget_512 = 512.0 * 1_000_000.0 / 48_000.0;
            println!(
                "{name} events={total} output={expected_len} avg_micros={average_micros:.1}                  pct_128frame_48k={:.1} pct_512frame_48k={:.1}",
                100.0 * average_micros / budget_128,
                100.0 * average_micros / budget_512,
            );
        }

        // Worst admitted solver shape: every generated/authored source
        // alternates note-ons and note-offs for one identity at one
        // offset, maximizing same-identity fail-safe fan-out at the cap.
        let dense = interleaved_sources(MAX_SOLVED_SAME_OFFSET_RUN, |index| {
            if index % 2 == 0 {
                note_on(0, 60)
            } else {
                note_off(0, 60)
            }
        });
        measure(
            "merge_solver_dense_same_offset_bound",
            &dense,
            0b111,
            MAX_SOLVED_SAME_OFFSET_RUN,
        );

        // Large same-offset normal-playback fast path beyond the solver
        // bound: no generated events and no note collision candidates,
        // so stable order passes through untouched after the linear scan.
        let fast_path = interleaved_sources(4_096, |_| param_event(0, 0.5));
        measure("merge_fast_path_large_same_offset", &fast_path, 0, 4_096);

        // Maximum accepted node union capacity with distributed offsets
        // (`max_events_per_span = 1024` plus the fixed ledger/chase/chunk
        // bounds) — the linear `O(total · k)` merge shape ordinary
        // playback scales with when no large constrained run exists.
        let distributed = interleaved_sources(NODE_UNION_EVENTS, |index| {
            param_event(u32::try_from(index).unwrap(), 0.5)
        });
        measure(
            "merge_node_max_union_distributed_offsets",
            &distributed,
            0,
            NODE_UNION_EVENTS,
        );
    }

    /// RT contract: the sparse constraint solver itself is allocation-free,
    /// including generated-source note collisions and cycle-capable input.
    #[test]
    fn rt_merge_constraint_solver_no_alloc() {
        let generated = [note_on(0, 60), note_off(0, 60)];
        let authored = [note_on(0, 64), note_off(0, 60)];
        let mut scratch = [param_event(0, 0.0); 8];
        let mut src_scratch = [0u8; 8];
        let mut order_scratch = vec![0u16; MERGE_ORDER_SCRATCH_U16_LEN];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let outcome = merge_call_events_with_generated_sources(
                &[&generated, &authored],
                0b01,
                &mut scratch,
                &mut src_scratch,
                &mut order_scratch,
            )
            .unwrap();
            assert_eq!(outcome.events.len(), 4);
            core::hint::black_box(outcome.events)
        });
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
        let mut order_scratch = vec![0u16; MERGE_ORDER_SCRATCH_U16_LEN];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            core::hint::black_box(
                merge_call_events(
                    &[&plan, &live],
                    &mut scratch,
                    &mut src_scratch,
                    &mut order_scratch,
                )
                .unwrap(),
            )
        });
        // Over-budget scratch truncates inside the same bounded loop.
        let mut small = [param_event(0, 0.0); 2];
        let mut small_src = [0u8; 2];
        let _ = assert_no_alloc::assert_no_alloc(|| {
            let outcome = merge_call_events(
                &[&plan, &live],
                &mut small,
                &mut small_src,
                &mut order_scratch,
            )
            .unwrap();
            assert_eq!(outcome.truncated, 1);
            core::hint::black_box(outcome.events)
        });
    }
}
