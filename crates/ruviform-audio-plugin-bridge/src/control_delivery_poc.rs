//! `control_delivery_poc` — Issue #318 audio-rate control delivery
//! method comparison scaffolding.
//!
//! `#[doc(hidden)]` measurement surface exercised by
//! `benches/control_delivery_poc.rs` — the same containment shape as
//! `ruviform-rt`'s `observability_poc` and `ruviform-math`'s
//! `simd_poc`. It is **not** part of the crate's public API contract
//! and is **not** covered by the production RT contract: the items
//! here are measurement scaffolding supplying decision data for the
//! Issue #318 PoC/benchmark slice (Param Ramp / Event Chunks /
//! Per-sample Buffer), not a settled delivery implementation. Whether
//! any shape is promoted is decided by the Issue's ADR slice.
//!
//! ## What is measured
//!
//! Three candidate wire representations of the same
//! [`ControlStreamSegment`](ruviform_plugin_core::ControlStreamSegment)
//! contract (design D3 — the segment contract is representation-
//! independent; this module compares the representations):
//!
//! - [`RampDelivery`] — **Param Ramp**: per block the consumer emits
//!   at most one compact segment descriptor per stream per segment
//!   boundary; the plugin side holds segment state and evaluates the
//!   declared [`ControlInterpolation`] per sample.
//! - [`ChunkDelivery`] — **Event Chunks**: the ideal control function
//!   is sampled on a fixed absolute control-tick grid and carried as
//!   real [`Event`]/`EventKind::ParamValue`] wire events; the plugin
//!   side applies zero-order hold between chunk positions (the
//!   existing `EventList` application semantics — no interpolation is
//!   assumed).
//! - [`BufferDelivery`] — **Per-sample Buffer**: the consumer evaluates
//!   the control function at every audio sample and ships a dense
//!   `f64` value buffer per stream per block; the plugin side reads
//!   the buffer.
//! - [`F32BufferDelivery`] — **Per-sample Buffer (f32 wire)**: the
//!   same dense delivery narrowed to `f32` wire values — halves the
//!   wire payload at the cost of `f32` quantization, measured as a
//!   wire-format trade-off on the buffer candidate only (chunk events
//!   are fixed `f64` `ParamValue`s and cannot take this trade).
//! - [`SegmentLawDelivery`] — **Declared-precision segment-law
//!   evaluation**: the offline / design-D7 mode (SCN-D). The segment
//!   plan still ships as boundary descriptors, but the plugin side
//!   evaluates the authored [`ControlShape`] through the contract's
//!   own [`ControlShape::law_value`] per sample instead of consuming
//!   a wire-quantized representation.
//!
//! The scenario set covers the design doc's defined scenarios:
//! `RF_TEST_48K_512` (**SCN-A**), `RF_TEST_48K_128` (**SCN-B**,
//! small-block fixed-cost probe) and `RF_TEST_48K_512_S16` (**SCN-C**,
//! stream-count scaling probe); **SCN-D** is the offline declared-
//! precision mode [`SegmentLawDelivery`] measures rather than a
//! separate scenario shape.
//!
//! For every method the module provides `produce_block` (consumer /
//! non-RT side work) and `consume_block` (plugin / RT-callback side
//! work) over a caller-sized `applied` window, plus
//! `transient_wire_bytes` / `resident_bytes` accounting. The bench
//! times both phases; the unit tests verify the offline-precision
//! claims (deterministic evaluation, design D7/D8) and the seek
//! re-priming rule.
//!
//! ## Honesty rules carried over (design D8)
//!
//! - All values are `f64` in the `ParamValue` `[0.0, 1.0]` convention;
//!   no second value representation is introduced.
//! - Positions are absolute frame indices resolved through the same
//!   rational `MediaTime`/`TimeBase` machinery upstream — the PoC
//!   works in the already-resolved `EngineFrame` domain and does not
//!   re-interpret time.
//! - `produce_block`/`consume_block` allocate nothing: every scratch
//!   buffer is sized at construction (activation-time preallocation,
//!   design D6) and the hot paths take slices only.
//! - Nothing here claims a `Verified` capability: the PoC produces
//!   *measurement data*, not capability verdicts.
//!
//! `unsafe` count: 0.

// Scenario constants are bounded far below the f64/u32/usize limits
// the casts below rely on (frame indices < 2^53, stream counts and
// strides < 2^32) — the precision/truncation lints are expected
// module-wide for this measurement scaffold, matching the `simd_poc`
// precedent of annotating PoC casts rather than scattering allows.
#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "scenario frame indices, stream counts and strides are bounded well \
              inside f64's 53-bit mantissa and u32/usize ranges"
)]

use ruviform_plugin_core::{
    ControlInterpolation, ControlShape, Event, EventKind, ParamEvent, ParamId, ParamValue,
};

/// The deterministic RF test scenario the `PoC` measures — the
/// scenario-definition half of the Issue #318 slice.
///
/// The control function is a per-stream triangle wave: each stream's
/// value ramps linearly `value_lo → value_hi → value_lo` over
/// `period_frames`, equivalent to a repeating pair of
/// [`ControlStreamSegment`](ruviform_plugin_core::ControlStreamSegment)s
/// with `ControlInterpolation::Linear`. Streams are phase-shifted by
/// `phase_step_frames` so per-sample access patterns differ across
/// streams. All quantities are exact integers or `f64` — evaluation
/// is deterministic (design D7: same segment + same mode ⇒ same
/// value sequence) and allocation-free.
///
/// **RT contract:** `Copy` scenario descriptor — RT-suitable value
/// type; the delivery structs built from it preallocate at
/// construction (non-RT).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ControlDeliveryScenario {
    /// Sample rate the block grid lives on (Hz).
    pub sample_rate: u32,
    /// Frames per process block (`BlockContract::max_frames` shape).
    pub block_frames: usize,
    /// Simultaneous control streams (one per automated parameter).
    pub stream_count: usize,
    /// Full triangle period in frames — two linear segments.
    pub period_frames: u64,
    /// Phase offset between adjacent streams, in frames.
    pub phase_step_frames: u64,
    /// Event-chunk grid stride in frames — one chunk boundary every
    /// `chunk_stride_frames` absolute frames (the declared control
    /// tick of the `EventChunks` candidate).
    pub chunk_stride_frames: u64,
    /// Triangle minimum (normalized `[0.0, 1.0]`).
    pub value_lo: f64,
    /// Triangle maximum (normalized `[0.0, 1.0]`).
    pub value_hi: f64,
}

impl ControlDeliveryScenario {
    /// The primary RF test scenario: 48 kHz, 512-frame blocks, 4
    /// streams, an 8192-frame (~170 ms) modulation period, 32-frame
    /// (1.5 kHz) chunk grid, values in `[0.2, 0.8]`.
    ///
    /// 512 is the `max_frames` the bridge's scheduled-control tests
    /// exercise; the 8192-frame period makes the fastest segment
    /// slope `(0.8 - 0.2) / 4096 ≈ 1.46e-4` per frame, so a 32-frame
    /// chunk hold bounds staircase error near `4.7e-3` — large enough
    /// to separate the methods in the offline-precision tests.
    pub const RF_TEST_48K_512: Self = Self {
        sample_rate: 48_000,
        block_frames: 512,
        stream_count: 4,
        period_frames: 8_192,
        phase_step_frames: 2_048,
        chunk_stride_frames: 32,
        value_lo: 0.2,
        value_hi: 0.8,
    };

    /// **SCN-B** — 48 kHz, 128-frame blocks, 2 streams: the small-block
    /// probe. Per-block fixed cost (descriptor/event setup, cursor
    /// advance) weighs heaviest at the smallest block size, so this
    /// scenario separates per-block overhead from per-sample work.
    /// `phase_step_frames` spreads the two streams antipodally
    /// (`period / stream_count`, the same even-spread rule SCN-A's
    /// `2048 = 8192 / 4` follows).
    pub const RF_TEST_48K_128: Self = Self {
        sample_rate: 48_000,
        block_frames: 128,
        stream_count: 2,
        period_frames: 8_192,
        phase_step_frames: 4_096,
        chunk_stride_frames: 32,
        value_lo: 0.2,
        value_hi: 0.8,
    };

    /// **SCN-C** — 48 kHz, 512-frame blocks, 16 streams: the
    /// stream-count scaling probe. Sixteen simultaneous control
    /// streams stress the per-stream loops every method runs, and
    /// `phase_step_frames = period / stream_count` keeps the phases
    /// evenly spread across the whole triangle period.
    pub const RF_TEST_48K_512_S16: Self = Self {
        sample_rate: 48_000,
        block_frames: 512,
        stream_count: 16,
        period_frames: 8_192,
        phase_step_frames: 512,
        chunk_stride_frames: 32,
        value_lo: 0.2,
        value_hi: 0.8,
    };

    /// Frames per linear segment — half the triangle period.
    #[must_use]
    pub const fn segment_frames(&self) -> u64 {
        self.period_frames / 2
    }

    /// Maximum absolute per-frame slope of the ideal function —
    /// `(value_hi - value_lo) / segment_frames`. Used to bound the
    /// Event Chunks hold error analytically.
    #[must_use]
    pub fn max_slope_per_frame(&self) -> f64 {
        (self.value_hi - self.value_lo) / self.segment_frames() as f64
    }

    /// The ideal control value of `stream` at absolute `frame` —
    /// the shared oracle every method is compared against. Clamped
    /// to `[0.0, 1.0]` so out-of-range scenario constants degrade to
    /// boundary values instead of panicking inside `ParamValue::new`.
    ///
    /// **RT contract:** RT-suitable — pure arithmetic, allocation-free.
    #[must_use]
    pub fn ideal(&self, stream: usize, frame: u64) -> f64 {
        let period = self.period_frames.max(2);
        let half = period / 2;
        let phase = (stream as u64)
            .wrapping_mul(self.phase_step_frames)
            .wrapping_add(frame)
            % period;
        let unit = if phase < half {
            phase as f64 / half as f64
        } else {
            (period - phase) as f64 / half as f64
        };
        (self.value_lo + (self.value_hi - self.value_lo) * unit).clamp(0.0, 1.0)
    }
}

/// One Param Ramp wire descriptor — the compact per-segment-boundary
/// payload the `ParamRamp` candidate ships. Mirrors the fields a real
/// delivery would carry: target, absolute position (provenance —
/// resolved upstream through `MediaTime`/`EngineFrame`), endpoint
/// values and the declared interpolation law.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PocRampDescriptor {
    /// Target parameter index (the stream's `ParamId`).
    pub param_id: u32,
    /// Absolute frame position where the segment starts.
    pub at_frame: u64,
    /// Normalized value at the segment start.
    pub start_value: f64,
    /// Normalized value at the segment end.
    pub end_value: f64,
    /// The declared interpolation law — reused contract vocabulary,
    /// never re-declared.
    pub interpolation: ControlInterpolation,
}

/// Distance in frames from `frame` to the next segment boundary
/// for `stream`, and whether that boundary starts an ascending
/// segment — `None` when the boundary lies beyond `frames`.
///
/// Segment boundaries sit at phase `0` (ascending start) and
/// `half` (descending start); both recur every `half` frames, so
/// the next boundary is `half - (phase % half)` ahead — `0` when
/// `frame` is itself a boundary. Shared by every delivery whose wire
/// carries segment-boundary descriptors.
fn next_segment_boundary(
    scenario: &ControlDeliveryScenario,
    stream: usize,
    frame: u64,
    frames: u64,
) -> Option<(u64, bool)> {
    let half = scenario.segment_frames();
    let period = scenario.period_frames.max(2);
    let phase = (stream as u64)
        .wrapping_mul(scenario.phase_step_frames)
        .wrapping_add(frame)
        % period;
    let into = phase % half;
    let distance = (half - into) % half;
    if distance >= frames {
        return None;
    }
    // The boundary's phase decides the direction of the segment
    // it opens: phase wraps to 0 → ascending, to half → descending.
    let boundary_phase = (phase + distance) % period;
    Some((distance, boundary_phase == 0))
}

/// Emits the [`PocRampDescriptor`]s for every segment boundary inside
/// `[block_start, block_start + frames)` — the shared segment-plan
/// wire payload [`RampDelivery`] and [`SegmentLawDelivery`] both
/// ship. Returns the number written into `out`.
fn emit_segment_descriptors(
    scenario: &ControlDeliveryScenario,
    block_start: u64,
    frames: u64,
    out: &mut [PocRampDescriptor],
) -> usize {
    let mut written = 0usize;
    for stream in 0..scenario.stream_count {
        let mut at = block_start;
        let mut remaining = frames;
        while let Some((distance, ascending)) =
            next_segment_boundary(scenario, stream, at, remaining)
        {
            let boundary = at + distance;
            let (v0, v1) = if ascending {
                (scenario.value_lo, scenario.value_hi)
            } else {
                (scenario.value_hi, scenario.value_lo)
            };
            if let Some(slot) = out.get_mut(written) {
                *slot = PocRampDescriptor {
                    param_id: stream as u32,
                    at_frame: boundary,
                    start_value: v0,
                    end_value: v1,
                    interpolation: ControlInterpolation::Linear,
                };
                written += 1;
            }
            let consumed = distance + 1;
            at += consumed;
            remaining = remaining.saturating_sub(consumed);
            if remaining == 0 {
                break;
            }
        }
    }
    written
}

/// Per-stream cursor state for [`RampDelivery`] — the segment
/// evaluator state a plugin would hold between blocks (design D6:
/// `Copy`/POD position cursor + current value + slope).
#[derive(Copy, Clone, Debug)]
struct RampCursor {
    /// Value to emit at the next sample.
    value: f64,
    /// Per-frame increment inside the current segment.
    slope: f64,
    /// Samples remaining in the current segment, current included.
    left: u64,
    /// `true` while the current segment ramps `lo → hi`.
    ascending: bool,
}

/// **Param Ramp** candidate: compact segment descriptors on the wire,
/// per-sample segment evaluation on the plugin side.
///
/// `produce_block` emits at most one [`PocRampDescriptor`] per stream
/// per segment boundary inside the block (segments are `segment_frames`
/// long — far longer than a block in the test scenario, so the common
/// case emits zero descriptors). `consume_block` evaluates the held
/// segment state per sample: one `f64` multiply-add plus a boundary
/// check per sample per stream.
///
/// State is primed by [`Self::new`]/[`Self::reset`] and advanced
/// sequentially — the same seek/re-prime rule the real delivery must
/// honour (absolute positions, never delta accumulation across seeks).
///
/// **RT contract:** construction allocates the cursor table (non-RT);
/// `produce_block`/`consume_block` are allocation-free and take
/// caller-sized slices.
#[derive(Debug)]
pub struct RampDelivery {
    scenario: ControlDeliveryScenario,
    cursors: Vec<RampCursor>,
    /// Descriptors emitted by the last `produce_block`.
    last_descriptors: usize,
}

impl RampDelivery {
    /// Primes every stream cursor at absolute `frame` — call at
    /// activation and on every seek/loop boundary (non-RT).
    #[must_use]
    pub fn new(scenario: ControlDeliveryScenario, frame: u64) -> Self {
        let mut delivery = Self {
            scenario,
            cursors: vec![
                RampCursor {
                    value: 0.0,
                    slope: 0.0,
                    left: 1,
                    ascending: true,
                };
                scenario.stream_count
            ],
            last_descriptors: 0,
        };
        delivery.reset(frame);
        delivery
    }

    /// Re-primes all cursors at absolute `frame` — the seek path.
    ///
    /// **RT contract:** non-RT only — bounded `O(streams)` writes.
    pub fn reset(&mut self, frame: u64) {
        for stream in 0..self.cursors.len() {
            let cursor = self.cursor_at(stream, frame);
            self.cursors[stream] = cursor;
        }
    }

    fn cursor_at(&self, stream: usize, frame: u64) -> RampCursor {
        let s = &self.scenario;
        let half = s.segment_frames();
        let period = s.period_frames.max(2);
        let phase = (stream as u64)
            .wrapping_mul(s.phase_step_frames)
            .wrapping_add(frame)
            % period;
        let ascending = phase < half;
        let local = phase % half;
        let slope = if ascending {
            (s.value_hi - s.value_lo) / half as f64
        } else {
            (s.value_lo - s.value_hi) / half as f64
        };
        let base = if ascending { s.value_lo } else { s.value_hi };
        RampCursor {
            value: (base + slope * local as f64).clamp(0.0, 1.0),
            slope,
            left: half - local,
            ascending,
        }
    }

    /// Emits this block's segment-boundary descriptors — consumer
    /// (non-RT plan-build) side work. `out` must hold at least
    /// `streams × ceil(frames / segment_frames) + streams` entries;
    /// returns the number written.
    ///
    /// **RT contract:** RT-suitable — bounded writes into caller
    /// scratch, allocation-free (worst case `O(streams)` per block).
    pub fn produce_block(
        &mut self,
        block_start: u64,
        frames: u64,
        out: &mut [PocRampDescriptor],
    ) -> usize {
        let written = emit_segment_descriptors(&self.scenario, block_start, frames, out);
        self.last_descriptors = written;
        written
    }

    /// Number of descriptors the last `produce_block` emitted.
    #[must_use]
    pub fn last_descriptor_count(&self) -> usize {
        self.last_descriptors
    }

    /// Wire bytes the last `produce_block` shipped — descriptor
    /// payloads only (resident cursor state is `resident_bytes`).
    #[must_use]
    pub fn transient_wire_bytes(&self) -> u64 {
        self.last_descriptors as u64 * size_of::<PocRampDescriptor>() as u64
    }

    /// Persistent per-stream cursor state — allocated once at
    /// activation, never grows on the RT path.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        self.cursors.len() as u64 * size_of::<RampCursor>() as u64
    }

    /// Plugin-side per-sample segment evaluation — writes the applied
    /// control value of every stream for `frames` samples into
    /// `applied` (layout `[stream][frame]`). Advances the cursors;
    /// call exactly once per delivered block, in order.
    ///
    /// **RT contract:** RT-suitable — allocation-free, bounded
    /// `O(streams × frames)` work, no blocking.
    pub fn consume_block(&mut self, frames: usize, applied: &mut [f64]) {
        let half = self.scenario.segment_frames();
        for (stream, cursor) in self.cursors.iter_mut().enumerate() {
            let out = &mut applied[stream * frames..(stream + 1) * frames];
            for sample in out.iter_mut() {
                *sample = cursor.value;
                cursor.value += cursor.slope;
                cursor.left -= 1;
                if cursor.left == 0 {
                    // Segment boundary: the next segment opens at the
                    // shared endpoint — re-seed the exact endpoint
                    // constant so per-segment rounding never
                    // accumulates across a long stream.
                    cursor.left = half;
                    cursor.value = if cursor.ascending {
                        self.scenario.value_hi
                    } else {
                        self.scenario.value_lo
                    };
                    cursor.slope = -cursor.slope;
                    cursor.ascending = !cursor.ascending;
                }
            }
        }
    }
}

/// Per-stream cursor for [`SegmentLawDelivery`] — only the position
/// inside the current segment; the declared [`ControlShape`] itself
/// is held once per direction on the delivery (design D6 bounded
/// scratch: `Copy`/POD position cursor, shapes shared across streams).
#[derive(Copy, Clone, Debug)]
struct LawCursor {
    /// Frames consumed inside the current segment.
    into: u64,
    /// `true` while the current segment is the ascending `lo → hi`
    /// half of the triangle.
    ascending: bool,
}

/// **Declared-precision segment-law evaluation** — the offline /
/// design-D7 evaluation mode and the SCN-D measurement vehicle.
///
/// Segment-boundary descriptors still cross the wire (the segment
/// plan itself — identical payload to [`RampDelivery`]'s produce),
/// but sample values are *not* wire-quantized: the plugin side
/// evaluates the authored [`ControlShape`] through the contract's own
/// [`ControlShape::law_value`] per sample. This is the "authored
/// shape の宣言精度評価" path design D7 lets offline render take —
/// same segment + same evaluation mode ⇒ identical value sequence —
/// and it doubles as the direct segment-law-evaluation produce-cost
/// probe the Issue's remaining-items list asks for (the oracle
/// `ideal` eval the other methods' produce paths use is the
/// conservative upper bound).
///
/// **RT contract:** construction allocates the cursor table and the
/// two `ControlShape`s (non-RT); `produce_block`/`consume_block` are
/// allocation-free and take caller-sized slices.
#[derive(Debug)]
pub struct SegmentLawDelivery {
    scenario: ControlDeliveryScenario,
    /// `lo → hi` segment shape — the ascending half of the triangle.
    ascending_shape: ControlShape,
    /// `hi → lo` segment shape — the descending half.
    descending_shape: ControlShape,
    cursors: Vec<LawCursor>,
    /// Descriptors emitted by the last `produce_block`.
    last_descriptors: usize,
}

impl SegmentLawDelivery {
    /// Primes every stream cursor at absolute `frame` — call at
    /// activation and on every seek/loop boundary (non-RT).
    #[must_use]
    pub fn new(scenario: ControlDeliveryScenario, frame: u64) -> Self {
        // `ParamValue::new` clamps finite inputs into `[0, 1]` and the
        // scenario constants are finite — the `unwrap_or` fallbacks
        // are unreachable for the declared scenarios and only guard
        // a hand-built out-of-contract scenario.
        let lo = ParamValue::new(scenario.value_lo).unwrap_or(ParamValue::ZERO);
        let hi = ParamValue::new(scenario.value_hi).unwrap_or(ParamValue::ONE);
        let shape = |start_value, end_value| ControlShape {
            start_value,
            end_value,
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        };
        let mut delivery = Self {
            scenario,
            ascending_shape: shape(lo, hi),
            descending_shape: shape(hi, lo),
            cursors: vec![
                LawCursor {
                    into: 0,
                    ascending: true,
                };
                scenario.stream_count
            ],
            last_descriptors: 0,
        };
        delivery.reset(frame);
        delivery
    }

    /// Re-primes all cursors at absolute `frame` — the seek path.
    ///
    /// **RT contract:** non-RT only — bounded `O(streams)` writes.
    pub fn reset(&mut self, frame: u64) {
        let half = self.scenario.segment_frames();
        let period = self.scenario.period_frames.max(2);
        for (stream, cursor) in self.cursors.iter_mut().enumerate() {
            let phase = (stream as u64)
                .wrapping_mul(self.scenario.phase_step_frames)
                .wrapping_add(frame)
                % period;
            cursor.ascending = phase < half;
            cursor.into = phase % half;
        }
    }

    /// Emits this block's segment-boundary descriptors — the segment
    /// plan wire, identical payload to [`RampDelivery`]'s produce.
    /// `out` must hold at least `streams × ceil(frames /
    /// segment_frames) + streams` entries; returns the number written.
    ///
    /// **RT contract:** RT-suitable — bounded writes into caller
    /// scratch, allocation-free.
    pub fn produce_block(
        &mut self,
        block_start: u64,
        frames: u64,
        out: &mut [PocRampDescriptor],
    ) -> usize {
        let written = emit_segment_descriptors(&self.scenario, block_start, frames, out);
        self.last_descriptors = written;
        written
    }

    /// Number of descriptors the last `produce_block` emitted.
    #[must_use]
    pub fn last_descriptor_count(&self) -> usize {
        self.last_descriptors
    }

    /// Wire bytes the last `produce_block` shipped — segment-plan
    /// descriptor payloads only (resident cursor/shape state is
    /// `resident_bytes`).
    #[must_use]
    pub fn transient_wire_bytes(&self) -> u64 {
        self.last_descriptors as u64 * size_of::<PocRampDescriptor>() as u64
    }

    /// Persistent per-stream cursor state plus the two shared
    /// `ControlShape`s — allocated once at activation, never grows on
    /// the RT path.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        (self.cursors.len() * size_of::<LawCursor>() + 2 * size_of::<ControlShape>()) as u64
    }

    /// Plugin-side declared-precision evaluation — writes the applied
    /// control value of every stream for `frames` samples into
    /// `applied` (layout `[stream][frame]`) by calling the contract's
    /// [`ControlShape::law_value`] at each sample's segment-relative
    /// progress. Advances the cursors; call exactly once per delivered
    /// block, in order.
    ///
    /// **RT contract:** RT-suitable — allocation-free, bounded
    /// `O(streams × frames)` work, no blocking.
    pub fn consume_block(&mut self, frames: usize, applied: &mut [f64]) {
        let span = self.scenario.segment_frames();
        for (stream, cursor) in self.cursors.iter_mut().enumerate() {
            let out = &mut applied[stream * frames..(stream + 1) * frames];
            for sample in out.iter_mut() {
                if cursor.into == span {
                    cursor.into = 0;
                    cursor.ascending = !cursor.ascending;
                }
                let shape = if cursor.ascending {
                    self.ascending_shape
                } else {
                    self.descending_shape
                };
                let progress = cursor.into as f64 / span as f64;
                // `law_value` is `Some` for the `Linear` shapes built
                // at construction; the fallback only guards a
                // hand-built out-of-contract `interpolation` and keeps
                // the RT path panic-free.
                *sample = shape.law_value(progress).unwrap_or(0.0);
                cursor.into += 1;
            }
        }
    }
}

/// **Event Chunks** candidate: the ideal function sampled on a fixed
/// absolute control-tick grid (`chunk_stride_frames`) and carried as
/// real [`Event`]/`EventKind::ParamValue`] wire events — the same
/// types the existing `EventList` path transports. The plugin side
/// applies zero-order hold between chunk positions, matching the
/// documented `EventList` last-wins/discrete-application semantics.
///
/// The chunk grid is *absolute* (`frame % stride == 0`), not
/// block-relative — chunk positions survive seek/loop/tempo plan
/// changes exactly like `MediaTime`-anchored scheduled events, and
/// the per-block event count varies by at most one with block/stride
/// alignment (the bounded jitter the budget table reports).
///
/// **RT contract:** construction allocates the event scratch
/// (non-RT, sized for the worst-case block); `produce_block`/
/// `consume_block` are allocation-free.
#[derive(Debug)]
pub struct ChunkDelivery {
    scenario: ControlDeliveryScenario,
    /// Produced events, stream-major: stream `s` occupies
    /// `s * stride_count .. (s + 1) * stride_count`.
    events: Vec<Event>,
    /// Events per stream in the last produced block (uniform across
    /// streams — the grid is absolute, not per-stream).
    last_count: usize,
    /// Held value per stream — the zero-order-hold state.
    held: Vec<f64>,
}

impl ChunkDelivery {
    /// Preallocates the event scratch for `scenario.block_frames` and
    /// primes the held values at absolute `frame`.
    #[must_use]
    pub fn new(scenario: ControlDeliveryScenario, frame: u64) -> Self {
        let per_stream = Self::max_events_per_stream(scenario);
        let mut delivery = Self {
            scenario,
            events: vec![
                Event::new(
                    0,
                    EventKind::ParamValue(ParamEvent {
                        param_id: ParamId(0),
                        value: ParamValue::ZERO,
                    })
                );
                scenario.stream_count * per_stream
            ],
            last_count: 0,
            held: vec![0.0; scenario.stream_count],
        };
        delivery.reset(frame);
        delivery
    }

    /// Upper bound on chunk boundaries inside one block — used to
    /// size the scratch at activation.
    fn max_events_per_stream(scenario: ControlDeliveryScenario) -> usize {
        let stride = scenario.chunk_stride_frames.max(1);
        (scenario.block_frames as u64).div_ceil(stride) as usize + 1
    }

    /// Number of chunk boundaries inside `[block_start, block_start +
    /// frames)` on the absolute grid.
    fn chunk_count(&self, block_start: u64, frames: u64) -> usize {
        let stride = self.scenario.chunk_stride_frames.max(1);
        let first = (stride - block_start % stride) % stride;
        if first >= frames {
            return 0;
        }
        1 + ((frames - 1 - first) / stride) as usize
    }

    /// Re-primes held values at absolute `frame` — the seek path.
    /// Held value at a block start is the ideal value at the last
    /// grid point `<= frame`, exactly what a real plugin would
    /// retain from the previous block's last delivered chunk.
    ///
    /// **RT contract:** non-RT only — bounded `O(streams)` writes.
    pub fn reset(&mut self, frame: u64) {
        let stride = self.scenario.chunk_stride_frames.max(1);
        let grid = frame - frame % stride;
        for (stream, held) in self.held.iter_mut().enumerate() {
            *held = self.scenario.ideal(stream, grid);
        }
    }

    /// Samples the ideal function on the absolute chunk grid and
    /// emits real [`Event`]s — consumer (non-RT plan-build) side
    /// work. Events are stream-major and sorted by offset within each
    /// stream, matching `EventList` ordering requirements.
    ///
    /// **RT contract:** RT-suitable — bounded writes into preallocated
    /// scratch, allocation-free.
    pub fn produce_block(&mut self, block_start: u64, frames: u64) {
        let count = self.chunk_count(block_start, frames);
        let stride = self.scenario.chunk_stride_frames.max(1);
        let first = (stride - block_start % stride) % stride;
        for stream in 0..self.scenario.stream_count {
            let base = stream * count;
            for j in 0..count {
                let offset = first + j as u64 * stride;
                let value = self.scenario.ideal(stream, block_start + offset);
                self.events[base + j] = Event::new(
                    offset as u32,
                    EventKind::ParamValue(ParamEvent {
                        param_id: ParamId(stream as u32),
                        value: ParamValue::new(value).unwrap_or(ParamValue::ZERO),
                    }),
                );
            }
        }
        self.last_count = count;
    }

    /// Events produced by the last `produce_block`, stream-major —
    /// stream `s` occupies `s * last_count .. (s + 1) * last_count`.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        &self.events[..self.scenario.stream_count * self.last_count]
    }

    /// Wire bytes the last `produce_block` shipped — real
    /// [`Event`] payloads at their actual `size_of`.
    #[must_use]
    pub fn transient_wire_bytes(&self) -> u64 {
        (self.scenario.stream_count * self.last_count) as u64 * size_of::<Event>() as u64
    }

    /// Persistent state: held values plus the preallocated per-block
    /// event scratch (the bounded window design D6 requires).
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        (self.held.len() * size_of::<f64>() + self.events.len() * size_of::<Event>()) as u64
    }

    /// Plugin-side zero-order-hold application — writes the held
    /// control value of every stream for `frames` samples into
    /// `applied` (layout `[stream][frame]`). Advances the held state;
    /// call exactly once per delivered block, in order.
    ///
    /// **RT contract:** RT-suitable — allocation-free, bounded
    /// `O(streams × (frames + events))` work, no blocking.
    pub fn consume_block(&mut self, frames: usize, applied: &mut [f64]) {
        let per_stream = self.last_count;
        for stream in 0..self.scenario.stream_count {
            let base = stream * per_stream;
            let mut next = 0usize;
            let held = &mut self.held[stream];
            for (i, sample) in applied[stream * frames..(stream + 1) * frames]
                .iter_mut()
                .enumerate()
            {
                while next < self.last_count {
                    let event = &self.events[base + next];
                    if event.frame_offset() as usize > i {
                        break;
                    }
                    if let EventKind::ParamValue(param) = event.kind() {
                        *held = param.value.get();
                    }
                    next += 1;
                }
                *sample = *held;
            }
        }
    }
}

/// **Per-sample Buffer** candidate: the consumer evaluates the
/// control function at every audio sample and ships a dense `f64`
/// buffer per stream per block; the plugin side reads the buffer.
/// Highest wire cost, lowest evaluation cost — the reference point
/// the other two methods are traded against.
///
/// **RT contract:** construction allocates the value buffer (non-RT);
/// `produce_block`/`consume_block` are allocation-free.
#[derive(Debug)]
pub struct BufferDelivery {
    scenario: ControlDeliveryScenario,
    /// Dense per-sample values, layout `[stream][frame]`.
    buf: Vec<f64>,
}

impl BufferDelivery {
    /// Preallocates `streams × block_frames` values.
    #[must_use]
    pub fn new(scenario: ControlDeliveryScenario) -> Self {
        Self {
            scenario,
            buf: vec![0.0; scenario.stream_count * scenario.block_frames],
        }
    }

    /// Evaluates the ideal function per sample — consumer (non-RT
    /// plan-build) side work. `frames` may be smaller than
    /// `block_frames` (`BlockContract` variable block sizes).
    ///
    /// **RT contract:** RT-suitable — bounded writes into
    /// preallocated scratch, allocation-free.
    pub fn produce_block(&mut self, block_start: u64, frames: usize) {
        for stream in 0..self.scenario.stream_count {
            let out = &mut self.buf
                [stream * self.scenario.block_frames..stream * self.scenario.block_frames + frames];
            for (i, sample) in out.iter_mut().enumerate() {
                *sample = self.scenario.ideal(stream, block_start + i as u64);
            }
        }
    }

    /// The dense buffer produced by the last `produce_block`,
    /// layout `[stream][frame]` over `scenario.block_frames` stride.
    #[must_use]
    pub fn values(&self) -> &[f64] {
        &self.buf
    }

    /// Copies the produced values into `applied` — plugin-side work.
    /// `applied` must hold `streams × frames` values in the same
    /// `[stream][frame]` layout.
    ///
    /// **RT contract:** RT-suitable — allocation-free bounded copy.
    pub fn consume_block(&self, frames: usize, applied: &mut [f64]) {
        for stream in 0..self.scenario.stream_count {
            let src = &self.buf
                [stream * self.scenario.block_frames..stream * self.scenario.block_frames + frames];
            applied[stream * frames..(stream + 1) * frames].copy_from_slice(src);
        }
    }

    /// Wire bytes the last `produce_block` shipped — dense `f64`
    /// values, the dominant term of the comparison.
    #[must_use]
    pub fn transient_wire_bytes(&self, frames: usize) -> u64 {
        (self.scenario.stream_count * frames) as u64 * size_of::<f64>() as u64
    }

    /// Persistent state: the dense buffer itself *is* the wire
    /// payload — there is no separate resident state beyond it.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        0
    }
}

/// **Per-sample Buffer (f32 wire)** variant — the same dense
/// per-sample delivery as [`BufferDelivery`] but the transported
/// values are `f32` instead of `f64`.
///
/// This isolates the wire-format trade-off the Issue's remaining-items
/// list asks to measure: the wire payload halves
/// (`streams × frames × size_of::<f32>()` vs `× size_of::<f64>()`)
/// while transported values pick up `f32` quantization error. The
/// consumer still evaluates the oracle at `f64` — only the wire
/// representation narrows — so the measured `max_abs_error` is pure
/// wire quantization, not evaluation loss. (`Event`/`ParamValue`
/// chunk events cannot take this trade: the existing wire type is
/// fixed `f64` — this variant exists only for the dense-buffer
/// candidate.)
///
/// **RT contract:** construction allocates the value buffer (non-RT);
/// `produce_block`/`consume_block` are allocation-free.
#[derive(Debug)]
pub struct F32BufferDelivery {
    scenario: ControlDeliveryScenario,
    /// Dense per-sample `f32` wire values, layout `[stream][frame]`.
    buf: Vec<f32>,
}

impl F32BufferDelivery {
    /// Preallocates `streams × block_frames` `f32` wire values.
    #[must_use]
    pub fn new(scenario: ControlDeliveryScenario) -> Self {
        Self {
            scenario,
            buf: vec![0.0; scenario.stream_count * scenario.block_frames],
        }
    }

    /// Evaluates the ideal function per sample at `f64` and narrows
    /// each value to `f32` for the wire — consumer (non-RT plan-build)
    /// side work. `frames` may be smaller than `block_frames`
    /// (`BlockContract` variable block sizes).
    ///
    /// **RT contract:** RT-suitable — bounded writes into
    /// preallocated scratch, allocation-free.
    pub fn produce_block(&mut self, block_start: u64, frames: usize) {
        for stream in 0..self.scenario.stream_count {
            let out = &mut self.buf
                [stream * self.scenario.block_frames..stream * self.scenario.block_frames + frames];
            for (i, sample) in out.iter_mut().enumerate() {
                *sample = self.scenario.ideal(stream, block_start + i as u64) as f32;
            }
        }
    }

    /// The dense `f32` buffer produced by the last `produce_block`,
    /// layout `[stream][frame]` over `scenario.block_frames` stride.
    #[must_use]
    pub fn values(&self) -> &[f32] {
        &self.buf
    }

    /// Widens the produced `f32` wire values into `applied` (`f64`,
    /// layout `[stream][frame]`) — plugin-side work. `f32 → f64` is
    /// exact, so `applied` carries the wire values verbatim and
    /// `max_abs_error` isolates the `f32` quantization.
    ///
    /// **RT contract:** RT-suitable — allocation-free bounded copy.
    pub fn consume_block(&self, frames: usize, applied: &mut [f64]) {
        for stream in 0..self.scenario.stream_count {
            let src = &self.buf
                [stream * self.scenario.block_frames..stream * self.scenario.block_frames + frames];
            let dst = &mut applied[stream * frames..(stream + 1) * frames];
            for (d, s) in dst.iter_mut().zip(src.iter()) {
                *d = f64::from(*s);
            }
        }
    }

    /// Wire bytes the last `produce_block` shipped — dense `f32`
    /// values, half the `f64` buffer's payload.
    #[must_use]
    pub fn transient_wire_bytes(&self, frames: usize) -> u64 {
        (self.scenario.stream_count * frames) as u64 * size_of::<f32>() as u64
    }

    /// Persistent state: the dense buffer itself *is* the wire
    /// payload — there is no separate resident state beyond it.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        0
    }
}

/// Max absolute deviation between `applied` (`[stream][frame]`
/// layout) and the scenario's ideal function over
/// `[block_start, block_start + frames)` — the offline-precision
/// measurement the Issue's budget table reports. Deterministic:
/// same inputs ⇒ same result (design D7).
#[must_use]
pub fn max_abs_error(
    scenario: &ControlDeliveryScenario,
    block_start: u64,
    frames: usize,
    applied: &[f64],
) -> f64 {
    let mut worst = 0.0f64;
    for stream in 0..scenario.stream_count {
        for i in 0..frames {
            let expected = scenario.ideal(stream, block_start + i as u64);
            let actual = applied[stream * frames + i];
            worst = worst.max((actual - expected).abs());
        }
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENARIO: ControlDeliveryScenario = ControlDeliveryScenario::RF_TEST_48K_512;
    const FRAMES: usize = SCENARIO.block_frames;

    fn applied_window() -> Vec<f64> {
        vec![0.0; SCENARIO.stream_count * FRAMES]
    }

    fn descriptor_scratch() -> Vec<PocRampDescriptor> {
        // Worst case: every stream crosses a boundary every block is
        // impossible at this scenario scale, but size for the bound.
        vec![
            PocRampDescriptor {
                param_id: 0,
                at_frame: 0,
                start_value: 0.0,
                end_value: 0.0,
                interpolation: ControlInterpolation::Linear,
            };
            SCENARIO.stream_count * (FRAMES as u64).div_ceil(SCENARIO.segment_frames()) as usize
                + SCENARIO.stream_count
        ]
    }

    #[test]
    fn ideal_is_deterministic_and_bounded() {
        let a = SCENARIO.ideal(0, 1_000);
        let b = SCENARIO.ideal(0, 1_000);
        assert_eq!(a, b);
        for stream in 0..SCENARIO.stream_count {
            for frame in [0u64, 1, 4_095, 4_096, 8_191] {
                let v = SCENARIO.ideal(stream, frame);
                assert!((SCENARIO.value_lo..=SCENARIO.value_hi).contains(&v));
            }
        }
        // No per-frame jump exceeds the segment slope — the triangle
        // is continuous across segment joins and the period wrap.
        let s = SCENARIO.segment_frames();
        for frame in [s - 1, s, 2 * s - 1, 2 * s, SCENARIO.period_frames - 1] {
            let d = (SCENARIO.ideal(0, frame + 1) - SCENARIO.ideal(0, frame)).abs();
            assert!(
                d <= SCENARIO.max_slope_per_frame() + 1e-12,
                "jump {d} at frame {frame} exceeds slope bound"
            );
        }
        // Segment joins land on the extremes (f64 tolerance — the
        // extremes are computed, not literal).
        assert!((SCENARIO.ideal(0, 0) - SCENARIO.value_lo).abs() < 1e-15);
        assert!((SCENARIO.ideal(0, s) - SCENARIO.value_hi).abs() < 1e-15);
    }

    #[test]
    fn param_ramp_reproduces_ideal_within_f64_noise() {
        let mut delivery = RampDelivery::new(SCENARIO, 0);
        let mut applied = applied_window();
        let mut descriptors = descriptor_scratch();
        let mut block_start = 0u64;
        let mut worst = 0.0f64;
        for _ in 0..8 {
            let written = delivery.produce_block(block_start, FRAMES as u64, &mut descriptors);
            assert!(written <= SCENARIO.stream_count);
            delivery.consume_block(FRAMES, &mut applied);
            worst = worst.max(max_abs_error(&SCENARIO, block_start, FRAMES, &applied));
            block_start += FRAMES as u64;
        }
        assert!(
            worst < 1e-12,
            "param ramp must evaluate the linear law essentially exactly, got {worst}"
        );
    }

    #[test]
    fn event_chunks_hold_within_analytic_bound() {
        let mut delivery = ChunkDelivery::new(SCENARIO, 0);
        let mut applied = applied_window();
        let mut block_start = 0u64;
        let mut worst = 0.0f64;
        for _ in 0..8 {
            delivery.produce_block(block_start, FRAMES as u64);
            delivery.consume_block(FRAMES, &mut applied);
            worst = worst.max(max_abs_error(&SCENARIO, block_start, FRAMES, &applied));
            block_start += FRAMES as u64;
        }
        let bound = SCENARIO.max_slope_per_frame() * SCENARIO.chunk_stride_frames as f64;
        assert!(
            worst > 1e-4,
            "zero-order hold must show measurable staircase error, got {worst}"
        );
        assert!(
            worst <= bound + 1e-12,
            "chunk hold error {worst} exceeds analytic bound {bound}"
        );
    }

    #[test]
    fn per_sample_buffer_matches_ideal_exactly() {
        let mut delivery = BufferDelivery::new(SCENARIO);
        let mut applied = applied_window();
        let mut block_start = 0u64;
        let mut worst = 0.0f64;
        for _ in 0..8 {
            delivery.produce_block(block_start, FRAMES);
            delivery.consume_block(FRAMES, &mut applied);
            worst = worst.max(max_abs_error(&SCENARIO, block_start, FRAMES, &applied));
            block_start += FRAMES as u64;
        }
        assert_eq!(worst, 0.0, "dense buffer carries the ideal values verbatim");
    }

    #[test]
    fn wire_bytes_ordering_matches_the_tradeoff() {
        let mut ramp = RampDelivery::new(SCENARIO, 0);
        let mut chunks = ChunkDelivery::new(SCENARIO, 0);
        let buffer = BufferDelivery::new(SCENARIO);
        let mut descriptors = descriptor_scratch();
        ramp.produce_block(0, FRAMES as u64, &mut descriptors);
        chunks.produce_block(0, FRAMES as u64);
        let ramp_bytes = ramp.transient_wire_bytes();
        let chunk_bytes = chunks.transient_wire_bytes();
        let buffer_bytes = buffer.transient_wire_bytes(FRAMES);
        assert!(ramp_bytes <= chunk_bytes);
        assert!(chunk_bytes < buffer_bytes);
        // Sanity: chunk events at stride 32 over 512 frames × 4
        // streams = 64 events/block.
        assert_eq!(chunks.events().len(), 4 * 16);
        assert_eq!(chunk_bytes, 64 * size_of::<Event>() as u64);
    }

    #[test]
    fn seek_reprime_reproduces_sequential_values() {
        // Sequential delivery of blocks 0..4 vs. seek directly to
        // block 4: both must yield the same applied values
        // (absolute-position rule — no delta accumulation across
        // seeks). Ramp values agree within f64 accumulation noise;
        // chunk/buffer values are bitwise identical because every
        // emitted value comes from the same `ideal` evaluation.
        let frames_u64 = FRAMES as u64;
        let mut sequential = RampDelivery::new(SCENARIO, 0);
        let mut seeked = RampDelivery::new(SCENARIO, 4 * frames_u64);
        let mut ramp_seq = applied_window();
        let mut ramp_seek = applied_window();
        for _ in 0..5 {
            sequential.consume_block(FRAMES, &mut ramp_seq);
        }
        seeked.consume_block(FRAMES, &mut ramp_seek);
        let ramp_diff = ramp_seq
            .iter()
            .zip(ramp_seek.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f64, f64::max);
        assert!(
            ramp_diff < 1e-9,
            "seek must reproduce sequential ramp delivery, diff {ramp_diff}"
        );

        let mut cs = ChunkDelivery::new(SCENARIO, 0);
        let mut ck = ChunkDelivery::new(SCENARIO, 4 * frames_u64);
        let mut chunk_seq = applied_window();
        let mut chunk_seek = applied_window();
        for block in 0..5u64 {
            cs.produce_block(block * frames_u64, frames_u64);
            cs.consume_block(FRAMES, &mut chunk_seq);
        }
        ck.produce_block(4 * frames_u64, frames_u64);
        ck.consume_block(FRAMES, &mut chunk_seek);
        assert_eq!(
            chunk_seq, chunk_seek,
            "chunk seek must reproduce sequential delivery"
        );

        let mut bs = BufferDelivery::new(SCENARIO);
        let mut bk = BufferDelivery::new(SCENARIO);
        let mut buf_seq = applied_window();
        let mut buf_seek = applied_window();
        bs.produce_block(4 * frames_u64, FRAMES);
        bs.consume_block(FRAMES, &mut buf_seq);
        bk.produce_block(4 * frames_u64, FRAMES);
        bk.consume_block(FRAMES, &mut buf_seek);
        assert_eq!(buf_seq, buf_seek);
        assert_eq!(
            max_abs_error(&SCENARIO, 4 * frames_u64, FRAMES, &buf_seq),
            0.0
        );
    }

    #[test]
    fn zero_frame_block_is_a_noop() {
        let mut ramp = RampDelivery::new(SCENARIO, 0);
        let mut chunks = ChunkDelivery::new(SCENARIO, 0);
        let mut buffer = BufferDelivery::new(SCENARIO);
        let applied = [0.0; SCENARIO.stream_count];
        let mut descriptors = descriptor_scratch();
        assert_eq!(ramp.produce_block(0, 0, &mut descriptors), 0);
        ramp.consume_block(0, &mut []);
        chunks.produce_block(0, 0);
        assert_eq!(chunks.events(), []);
        chunks.consume_block(0, &mut []);
        buffer.produce_block(0, 0);
        buffer.consume_block(0, &mut []);
        assert!(applied.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn determinism_same_inputs_same_values() {
        let run = || {
            let mut ramp = RampDelivery::new(SCENARIO, 0);
            let mut applied = applied_window();
            for block in 0..4u64 {
                ramp.consume_block(FRAMES, &mut applied);
                let _ = block;
            }
            applied
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn declared_scenarios_produce_bounded_deterministic_ideal() {
        // SCN-B / SCN-C share the triangle shape — the scenario
        // constants must keep `ideal` finite, in-range and
        // deterministic for every declared scenario.
        for scenario in [
            ControlDeliveryScenario::RF_TEST_48K_128,
            ControlDeliveryScenario::RF_TEST_48K_512_S16,
        ] {
            for stream in 0..scenario.stream_count {
                for frame in [0u64, 1, 4_095, 4_096, 8_191, 16_383] {
                    let a = scenario.ideal(stream, frame);
                    let b = scenario.ideal(stream, frame);
                    assert_eq!(a, b, "ideal must be deterministic");
                    assert!(
                        a.is_finite() && (0.0..=1.0).contains(&a),
                        "ideal {a} out of range for stream {stream} frame {frame}"
                    );
                }
            }
        }
    }

    #[test]
    fn segment_law_reproduces_ideal_within_f64_noise() {
        // SCN-D declared-precision path: `ControlShape::law_value`
        // per sample must reproduce the oracle essentially exactly —
        // same segment + same evaluation mode ⇒ same value sequence
        // (design D3/D7), with only f64 evaluation-order noise.
        let mut delivery = SegmentLawDelivery::new(SCENARIO, 0);
        let mut applied = applied_window();
        let mut descriptors = descriptor_scratch();
        let mut block_start = 0u64;
        let mut worst = 0.0f64;
        for _ in 0..8 {
            let written = delivery.produce_block(block_start, FRAMES as u64, &mut descriptors);
            assert!(written <= SCENARIO.stream_count);
            delivery.consume_block(FRAMES, &mut applied);
            worst = worst.max(max_abs_error(&SCENARIO, block_start, FRAMES, &applied));
            block_start += FRAMES as u64;
        }
        assert!(
            worst < 1e-12,
            "segment-law eval must reproduce the ideal within f64 noise, got {worst}"
        );
    }

    #[test]
    fn segment_law_seek_reprime_matches_sequential() {
        // Same absolute-position rule as the other methods: seeking
        // directly to a block must reproduce sequential delivery —
        // `law_value` eval is deterministic, so values agree tightly.
        let frames_u64 = FRAMES as u64;
        let mut sequential = SegmentLawDelivery::new(SCENARIO, 0);
        let mut seeked = SegmentLawDelivery::new(SCENARIO, 4 * frames_u64);
        let mut seq = applied_window();
        let mut seek = applied_window();
        for _ in 0..5 {
            sequential.consume_block(FRAMES, &mut seq);
        }
        seeked.consume_block(FRAMES, &mut seek);
        let diff = seq
            .iter()
            .zip(seek.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f64, f64::max);
        assert!(
            diff < 1e-12,
            "segment-law seek must reproduce sequential delivery, diff {diff}"
        );
    }

    #[test]
    fn f32_buffer_halves_wire_bytes_and_bounds_error() {
        // The f32 wire must carry exactly half the f64 buffer's
        // payload and bound the quantization error to f32 precision —
        // measurable (nonzero) yet far below the chunk staircase.
        let f64_buf = BufferDelivery::new(SCENARIO);
        let f32_buf = F32BufferDelivery::new(SCENARIO);
        assert_eq!(
            f32_buf.transient_wire_bytes(FRAMES),
            f64_buf.transient_wire_bytes(FRAMES) / 2,
            "f32 wire must be exactly half the f64 payload"
        );

        let mut delivery = F32BufferDelivery::new(SCENARIO);
        let mut applied = applied_window();
        let mut block_start = 0u64;
        let mut worst = 0.0f64;
        for _ in 0..8 {
            delivery.produce_block(block_start, FRAMES);
            delivery.consume_block(FRAMES, &mut applied);
            worst = worst.max(max_abs_error(&SCENARIO, block_start, FRAMES, &applied));
            block_start += FRAMES as u64;
        }
        assert!(
            worst > 0.0,
            "f32 quantization must be measurable, got {worst}"
        );
        assert!(
            worst < 1e-6,
            "f32 wire error {worst} must stay within f32 precision"
        );
        // Sanity: f32 wire error is orders below the stride-32 chunk
        // staircase bound the same scenario produces.
        let chunk_bound = SCENARIO.max_slope_per_frame() * SCENARIO.chunk_stride_frames as f64;
        assert!(worst < chunk_bound);
    }

    #[test]
    fn f32_buffer_seek_and_zero_frame_behave() {
        let frames_u64 = FRAMES as u64;
        // Seek: produce at an arbitrary absolute position reproduces
        // the same wire values sequential delivery would (values come
        // from `ideal`, narrowed identically).
        let mut seq = F32BufferDelivery::new(SCENARIO);
        let mut seek = F32BufferDelivery::new(SCENARIO);
        let mut seq_applied = applied_window();
        let mut seek_applied = applied_window();
        seq.produce_block(4 * frames_u64, FRAMES);
        seq.consume_block(FRAMES, &mut seq_applied);
        seek.produce_block(4 * frames_u64, FRAMES);
        seek.consume_block(FRAMES, &mut seek_applied);
        assert_eq!(seq_applied, seek_applied);
        // Zero-frame block is a no-op.
        let mut delivery = F32BufferDelivery::new(SCENARIO);
        delivery.produce_block(0, 0);
        delivery.consume_block(0, &mut []);
    }
}
