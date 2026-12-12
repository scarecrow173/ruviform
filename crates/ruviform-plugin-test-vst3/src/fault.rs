//! The `test_fault` signal law: an in-band armed-fault parameter and
//! a pass-through processor that executes the armed fault inside the
//! `process()` call that carries the arming event.
//!
//! ## Fault parameter law
//!
//! `Fault` is parameter id `0` with a plain (host-visible) range of
//! `[0.0, 9.0]`, default `0.0`, stepped (VST3 `stepCount = 8`
//! intervals → nine discrete levels). The normalized domain is the
//! [`ParamInfo`] linear law (`plain = normalized * 9.0`), so the
//! armed modes are reached through ordinary `ParamValue` events —
//! no argv, no env vars, no out-of-band channel:
//!
//! | plain value | mode | `process()` behavior |
//! | ----------- | ---- | -------------------- |
//! | `[0.0, 1.0)` | `none` | pass-through only — fully inert |
//! | `[1.0, 2.0)` | `abort` | `std::process::abort()` |
//! | `[2.0, 3.0)` | `exit` | `std::process::exit(code)` — `code = round((plain - 2.0) * 100)` clamped to `[0, 100]` |
//! | `[3.0, 4.0)` | `hang` | never returns (bounded spin) |
//! | `[4.0, 5.0)` | `error` | returns `ProcessStatus::Error` — a defined rejection, not a crash |
//! | `[5.0, 6.0)` | `rt_alloc` | heap-allocates inside `process()` (a bounded 4 KiB `Vec`) and writes the buffer's byte into `output[0][0]` — the `200.0` marker |
//! | `[6.0, 7.0)` | `bad_time` | returns `Continue` with `TAIL_INFINITE` — a zero-tail fixture claiming an unbounded tail |
//! | `[7.0, 8.0]` | `invalid` | fills every output sample with NaN — an invalid audio state |
//! | `(8.0, 9.0]` | `permission_denied` | pass-through in `process()`; armed state save/restore refuses with the fixture's permission-denial diagnostic |
//!
//! The mode is the *floor* of the plain value — any value inside a
//! mode's unit band selects that mode, so automation jitter inside a
//! band cannot change the fault — except the `(8.0, 9.0]` extension
//! band, which starts *after* exact `8.0` so the `invalid` endpoint
//! keeps its numeric meaning. `exit` additionally carries its code
//! in the fractional part, giving `plain 2.42` → `exit(42)` while
//! `plain 2.0` → `exit(0)` (a voluntary clean exit is still a plugin
//! failure to the host).
//!
//! ## Arming contract
//!
//! The armed value is the *last* `Fault` `ParamValue` event of the
//! block, persisted across blocks like `test_gain`'s gain. The fault
//! executes at the **end** of the `process()` call of the block that
//! carried the arming event — the armed block's audio is still
//! written (pass-through) before the mode dispatches. Mode `none`
//! (the default) never dispatches: unarmed blocks are pure
//! pass-through, safe under `full_series` and `rt_` tests.
//!
//! `abort`/`exit`/`hang` intentionally kill or wedge the *host
//! process* — they must only ever run inside the L1 out-of-process
//! child. `error`/`rt_alloc`/`bad_time`/`invalid` stay defined and
//! non-fatal — safe to exercise in-process.
//!
//! ## Detection contract
//!
//! `rt_alloc` is the RT-allocation fault: it allocates inside
//! `process()` and writes `f32::from(0xC8)` = `200.0` — read *from*
//! the heap buffer — into `output[0][0]`. A host-side allocator
//! cannot observe the fixture's heap (and nothing crosses the L1
//! process boundary), so the marker is the fixture's own report that
//! the violation ran — the sample domain makes it unmissable to a
//! scanning oracle.
//!
//! `bad_time`/`invalid` are the bad-timestamp / invalid-state faults:
//! a zero-tail pass-through fixture reporting `TAIL_INFINITE`
//! (`getTailSamples` = `0xFFFFFFFF`, VST3's `kInfiniteTail`) and a
//! full-NaN output block. Both surface on ordinary neutral results —
//! `ProcessResult::tail_frames` and the delivered samples — no side
//! channel required.
//!
//! [`TestFaultProcessor`] implements the shared neutral
//! [`PluginProcessor`] contract; the fault law is this fixture's own.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use ruviform_plugin_core::{
    BufferView, BufferViewMut, EventKind, EventList, ParamFlags, ParamId, ParamInfo,
    PluginProcessor, PrepareError, ProcessConfig, ProcessContext, ProcessResult, ProcessStatus,
    TransportInfo,
};
use vst3::Steinberg::TUID;
use vst3::uid;

use crate::component::{ComponentStateSurface, TestComponent};

/// VST3 parameter id of the fault parameter.
pub(crate) const FAULT_PARAM_ID: u32 = 0;

/// The `Fault` parameter descriptor — plain range `[0.0, 9.0]`,
/// default `0.0` (`none`), automatable and stepped (nine modes).
pub(crate) const FAULT_PARAM: ParamInfo = ParamInfo {
    id: ParamId(FAULT_PARAM_ID),
    name: "Fault",
    unit: "",
    min_value: 0.0,
    max_value: 9.0,
    default_value: 0.0,
    flags: ParamFlags::AUTOMATABLE.union(ParamFlags::STEPPED),
};

/// VST3 `ParameterInfo::stepCount` for the fault parameter — eight
/// steps means nine discrete modes (`none`/`abort`/`exit`/`hang`/
/// `error`/`rt_alloc`/`bad_time`/`invalid`/`permission_denied`).
pub(crate) const FAULT_STEP_COUNT: i32 = 8;

/// The `rt_alloc` mode's heap allocation size — a bounded 4 KiB
/// `Vec` created inside `process()`. The size is fixed so every
/// armed block's churn is identical and bounded.
const RT_ALLOC_CAPACITY: usize = 4096;

/// The byte `rt_alloc` fills its heap buffer with — `f32::from` of it
/// is `200.0`, far outside the legal sample domain. `process()` then
/// writes `f32::from(buf[0])` *read from the buffer* into
/// `output[0][0]`, so the marker proves the heap round-trip ran.
const RT_ALLOC_FILL: u8 = 0xC8;

/// `test_fault`'s controller class ID — a fresh `uid` for the test
/// suite, distinct from both `test_gain`'s controller and the adapter
/// fixture's controller CIDs.
pub(crate) const FAULT_CONTROLLER_CID: TUID =
    uid(0x4B9D_2F73, 0x8E1C_6A05, 0xB3F8_4D97, 0xE5A1_0C46);

// ---------------------------------------------------------------------------
// Fault state codec + shared state
// ---------------------------------------------------------------------------

/// Fault-state blob magic — `"RFFD"` (Ruviform Fault Fixture state),
/// distinct from `test_stateful`'s `"RFST"` format.
const STATE_MAGIC: u32 = u32::from_le_bytes(*b"RFFD");
/// Current fault-state format version.
const STATE_VERSION: u32 = 1;
/// Exact v1 length: magic + version + one `f64` + checksum.
pub(crate) const STATE_BLOB_LEN: usize = 20;

/// FNV-1a-32 over the blob's first 16 bytes.
fn state_checksum(core: &[u8]) -> u32 {
    const FNV_OFFSET: u32 = 0x811C_9DC5;
    const FNV_PRIME: u32 = 0x0100_0193;
    let mut hash = FNV_OFFSET;
    for &byte in core {
        hash = (hash ^ u32::from(byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Serializes one plain fault value into the deterministic v1 blob.
pub(crate) fn encode_state_blob(plain: f64) -> [u8; STATE_BLOB_LEN] {
    let mut blob = [0_u8; STATE_BLOB_LEN];
    blob[0..4].copy_from_slice(&STATE_MAGIC.to_le_bytes());
    blob[4..8].copy_from_slice(&STATE_VERSION.to_le_bytes());
    blob[8..16].copy_from_slice(&plain.to_bits().to_le_bytes());
    let checksum = state_checksum(&blob[0..16]);
    blob[16..20].copy_from_slice(&checksum.to_le_bytes());
    blob
}

/// Decodes one exact v1 fault-state blob — `None` on bad shape,
/// version, checksum, or a non-finite payload.
pub(crate) fn decode_state_blob(blob: &[u8]) -> Option<f64> {
    if blob.len() != STATE_BLOB_LEN {
        return None;
    }
    if u32::from_le_bytes(blob[0..4].try_into().ok()?) != STATE_MAGIC {
        return None;
    }
    if u32::from_le_bytes(blob[4..8].try_into().ok()?) != STATE_VERSION {
        return None;
    }
    if u32::from_le_bytes(blob[16..20].try_into().ok()?) != state_checksum(&blob[0..16]) {
        return None;
    }
    let plain = f64::from_bits(u64::from_le_bytes(blob[8..16].try_into().ok()?));
    plain.is_finite().then_some(plain)
}

/// Rejection code: plugin-originated permission/capability refusal.
const STATE_REJECTION_PERMISSION_DENIED: u32 = 1;
/// Rejection code: ordinary malformed/stream state failure.
const STATE_REJECTION_GENERIC: u32 = 2;
/// Packs the seam diagnostic: bits 16-31 generation, bits 0-15 code.
const fn pack_state_rejection(generation: u32, code: u32) -> u32 {
    (generation << 16) | code
}

/// The fault parameter's shared state — the processor's armed value
/// plus the explicit state-rejection diagnostic surfaced through
/// `IRvfStatePermission`. Atomics keep the non-RT state verbs and the
/// RT processor from sharing a lock.
pub(crate) struct SharedFault {
    /// The armed plain fault value as `f64` bits.
    armed: AtomicU64,
    /// Packed rejection diagnostic; zero means no rejection yet.
    rejection: AtomicU32,
}

impl SharedFault {
    /// A fresh cell at the parameter default.
    pub(crate) fn new() -> Self {
        Self {
            armed: AtomicU64::new(FAULT_PARAM.default_value.to_bits()),
            rejection: AtomicU32::new(0),
        }
    }

    /// Current armed plain value.
    pub(crate) fn armed(&self) -> f64 {
        f64::from_bits(self.armed.load(Ordering::Acquire))
    }

    /// Stores the armed plain value.
    pub(crate) fn store_armed(&self, plain: f64) {
        self.armed.store(plain.to_bits(), Ordering::Release);
    }

    /// Whether the state-permission trigger `(8.0, 9.0]` is armed.
    fn permission_armed(&self) -> bool {
        decode_fault(self.armed()).0 == FaultMode::PermissionDenied
    }

    /// Records one state rejection as a fresh packed generation.
    fn record_rejection(&self, code: u32) {
        let mut current = self.rejection.load(Ordering::Acquire);
        loop {
            let generation = (current >> 16).wrapping_add(1);
            let next = pack_state_rejection(generation, code);
            match self.rejection.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(observed) => current = observed,
            }
        }
    }
}

impl ComponentStateSurface for SharedFault {
    fn set_component_state(&self, bytes: &[u8]) -> bool {
        if self.permission_armed() {
            self.record_rejection(STATE_REJECTION_PERMISSION_DENIED);
            return false;
        }
        let Some(plain) = decode_state_blob(bytes) else {
            self.record_rejection(STATE_REJECTION_GENERIC);
            return false;
        };
        self.store_armed(plain.clamp(FAULT_PARAM.min_value, FAULT_PARAM.max_value));
        true
    }

    fn component_state_blob(&self) -> Option<Vec<u8>> {
        if self.permission_armed() {
            self.record_rejection(STATE_REJECTION_PERMISSION_DENIED);
            return None;
        }
        Some(encode_state_blob(self.armed()).to_vec())
    }

    fn state_rejection(&self) -> u32 {
        self.rejection.load(Ordering::Acquire)
    }
}

impl ComponentStateSurface for Arc<SharedFault> {
    fn set_component_state(&self, bytes: &[u8]) -> bool {
        self.as_ref().set_component_state(bytes)
    }

    fn component_state_blob(&self) -> Option<Vec<u8>> {
        self.as_ref().component_state_blob()
    }

    fn state_rejection(&self) -> u32 {
        self.as_ref().state_rejection()
    }
}

/// The armed fault mode — the unit band of the plain `Fault` value.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum FaultMode {
    /// `[0.0, 1.0)` — pass-through only; the unarmed default.
    None,
    /// `[1.0, 2.0)` — `std::process::abort()`.
    Abort,
    /// `[2.0, 3.0)` — `std::process::exit(code)`.
    Exit,
    /// `[3.0, 4.0)` — never returns.
    Hang,
    /// `[4.0, 5.0)` — defined `ProcessStatus::Error` rejection.
    Error,
    /// `[5.0, 6.0)` — heap-allocates inside `process()` and marks
    /// `output[0][0]` — the RT-allocation fault.
    RtAlloc,
    /// `[6.0, 7.0)` — claims `TAIL_INFINITE` — the bad-timestamp
    /// fault.
    BadTime,
    /// `[7.0, 8.0]` — fills outputs with NaN — the invalid-state
    /// fault.
    Invalid,
    /// `(8.0, 9.0]` — the non-RT state-permission trigger. Processing
    /// stays pass-through; armed state save/restore refuses with the
    /// fixture's explicit permission-denial diagnostic.
    PermissionDenied,
}

/// Decodes a plain `Fault` value into `(mode, exit_code)`.
///
/// The mode is `floor(plain)` clamped to `[0, 8]`; `exit_code` is
/// `round((plain - 2.0) * 100)` clamped to `[0, 100]` and meaningful
/// only for [`FaultMode::Exit`]. Pure and total — safe to unit test
/// for every input including values outside the declared domain.
#[must_use]
pub(crate) fn decode_fault(plain: f64) -> (FaultMode, u32) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to [0.0, 8.0] before the cast — values are small non-negative integers"
    )]
    let mode = if plain > 8.0 && plain <= 9.0 {
        // The extension band starts *after* exact 8.0 so the existing
        // `invalid` endpoint keeps its numeric meaning unchanged.
        FaultMode::PermissionDenied
    } else {
        let index = plain.floor().clamp(0.0, 8.0) as u32;
        match index {
            0 => FaultMode::None,
            1 => FaultMode::Abort,
            2 => FaultMode::Exit,
            3 => FaultMode::Hang,
            4 => FaultMode::Error,
            5 => FaultMode::RtAlloc,
            6 => FaultMode::BadTime,
            _ => FaultMode::Invalid,
        }
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the result is clamped to [0.0, 100.0] before the cast"
    )]
    let exit_code = if mode == FaultMode::Exit {
        (((plain - 2.0) * 100.0).round().clamp(0.0, 100.0)) as u32
    } else {
        0
    };
    (mode, exit_code)
}

/// Copies `input` to `output` channel-for-channel — the trivial
/// pass-through DSP law shared by `test_fault` (unarmed/`none`) and
/// `test_editor`. `frames` is bounded by the shorter side; missing
/// channels are skipped (the views guarantee uniform lengths, so
/// this is only defensive).
pub(crate) fn pass_through<I: BufferView, O: BufferViewMut>(
    inputs: &[I],
    outputs: &mut [O],
    frames: usize,
) {
    let Some((input, output)) = inputs.first().zip(outputs.first_mut()) else {
        return;
    };
    let channels = input.channels().min(output.channels());
    for channel in 0..channels {
        let (Some(src), Some(dst)) = (input.channel(channel), output.channel_mut(channel)) else {
            continue;
        };
        let limit = frames.min(src.len()).min(dst.len());
        dst[..limit].copy_from_slice(&src[..limit]);
    }
}

/// The `test_fault` processor — pass-through DSP plus the armed-fault
/// dispatch. The armed plain value persists across blocks (the last
/// `Fault` event wins); the mode decodes at the end of every block.
pub(crate) struct TestFaultProcessor {
    /// Shared armed state — the RT processor and the non-RT state
    /// surface read/write the same cell without a lock.
    shared: Arc<SharedFault>,
}

impl TestFaultProcessor {
    /// A fresh processor at the parameter default (`armed = 0.0` —
    /// fully inert).
    ///
    /// **RT contract:** RT-suitable — pure.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(SharedFault::new()),
        }
    }

    /// The shared cell the component state surface uses.
    pub(crate) fn shared(&self) -> Arc<SharedFault> {
        Arc::clone(&self.shared)
    }
}

impl PluginProcessor for TestFaultProcessor {
    /// Activation hook — resets the armed value to the parameter
    /// default so every `setupProcessing` starts unarmed.
    /// Non-RT (may allocate; this implementation does not need to).
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        self.shared.store_armed(FAULT_PARAM.default_value);
        Ok(())
    }

    /// Runs one block: pass-through copy, then armed-value update from
    /// the block's `Fault` events, then the mode dispatch.
    ///
    /// The dispatch runs *after* the audio is written so the armed
    /// block's output is defined before `abort`/`exit`/`hang`/`error`
    /// takes effect. `abort`/`exit`/`hang` diverge — they never
    /// return a `ProcessResult`.
    ///
    /// **RT contract:** the `none` path is RT-suitable — bounded
    /// `O(frames × channels + events)` work; no allocation, locking,
    /// waiting or I/O. The armed paths intentionally violate RT
    /// rules (that is the fault under test).
    fn process<I, O>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        let frames = inputs
            .first()
            .map_or(0, BufferView::frames)
            .min(outputs.first().map_or(0, BufferView::frames));
        pass_through(inputs, outputs, frames);

        for event in events.iter() {
            let EventKind::ParamValue(param) = event.kind() else {
                continue;
            };
            if param.param_id != FAULT_PARAM.id {
                continue;
            }
            // Last event wins — the armed value is the final `Fault`
            // point of the block regardless of frame offset.
            self.shared
                .store_armed(FAULT_PARAM.denormalize(param.value));
        }

        let result = if inputs.is_empty() || outputs.is_empty() {
            ProcessResult::SLEEP
        } else {
            ProcessResult::CONTINUE
        };
        let (mode, exit_code) = decode_fault(self.shared.armed());
        match mode {
            FaultMode::None | FaultMode::PermissionDenied => result,
            FaultMode::Error => ProcessResult::new(ProcessStatus::Error, ProcessResult::TAIL_NONE),
            FaultMode::RtAlloc => {
                // The RT violation under test: a bounded heap
                // allocation inside `process()`. `black_box` keeps the
                // compiler from eliding the round-trip, and the marker
                // is read *from* the buffer so the sample proves the
                // allocation ran.
                let buf = vec![RT_ALLOC_FILL; RT_ALLOC_CAPACITY];
                std::hint::black_box(&buf);
                if let Some(first) = outputs
                    .first_mut()
                    .and_then(|o| o.channel_mut(0))
                    .and_then(|c| c.first_mut())
                {
                    *first = f32::from(buf[0]);
                }
                result
            }
            FaultMode::BadTime => {
                ProcessResult::new(ProcessStatus::Continue, ProcessResult::TAIL_INFINITE)
            }
            FaultMode::Invalid => {
                for output in outputs.iter_mut() {
                    for channel in 0..output.channels() {
                        if let Some(data) = output.channel_mut(channel) {
                            data.fill(f32::NAN);
                        }
                    }
                }
                result
            }
            FaultMode::Abort => std::process::abort(),
            FaultMode::Exit => {
                std::process::exit(i32::try_from(exit_code).unwrap_or(i32::MAX));
            }
            FaultMode::Hang => loop {
                std::hint::spin_loop();
            },
        }
    }
}

/// `test_fault`'s component — the shared [`TestComponent`] shell over
/// [`TestFaultProcessor`]. The associated `CID`/`new` keep the same
/// surface shape as [`crate::component::TestGainComponent`].
pub(crate) type TestFaultComponent = TestComponent<TestFaultProcessor>;

impl TestComponent<TestFaultProcessor> {
    /// The component class ID — a fresh `uid` for the test suite,
    /// distinct from `test_gain`'s component CID.
    pub(crate) const CID: TUID = uid(0x7C3A_91E4, 0x5F2B_8D61, 0xA4E7_0C93, 0xD8B5_6F2A);

    pub(crate) fn new() -> Self {
        let processor = TestFaultProcessor::new();
        let shared = processor.shared();
        Self::with_state(FAULT_CONTROLLER_CID, FAULT_PARAM.id, processor, shared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
    use ruviform_plugin_core::{Event, ParamEvent, ParamValue};

    fn fault_event(normalized: f64) -> Event {
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: FAULT_PARAM.id,
                value: ParamValue::new(normalized).unwrap(),
            }),
        )
    }

    /// Runs one block through the neutral contract — the same call
    /// shape the component's `process` makes. Only `none`/`error`
    /// modes are exercised here: `abort`/`exit`/`hang` would kill or
    /// wedge the test binary itself.
    fn run_block(
        processor: &mut TestFaultProcessor,
        input: &[Vec<f32>],
        output: &mut [Vec<f32>],
        events: &[Event],
    ) -> ProcessResult {
        let frames = u32::try_from(input.first().map_or(0, Vec::len)).unwrap_or(u32::MAX);
        let in_views: Vec<_> = input.iter().map(|c| &c[..]).collect();
        let inputs = [PlanarBufferView::new(&in_views).unwrap()];
        let mut out_views: Vec<_> = output.iter_mut().map(|c| &mut c[..]).collect();
        let mut outputs = [PlanarBufferViewMut::new(&mut out_views).unwrap()];
        let list = EventList::new(events, frames).unwrap();
        let mut context = ProcessContext::new();
        processor.process(&inputs, &mut outputs, list, None, &mut context)
    }

    /// `decode_fault` maps every plain band to its mode; `exit` codes
    /// decode from the fractional band; out-of-domain values clamp.
    #[test]
    fn decode_fault_maps_bands_and_exit_codes() {
        assert_eq!(decode_fault(0.0), (FaultMode::None, 0));
        assert_eq!(decode_fault(0.99), (FaultMode::None, 0));
        assert_eq!(decode_fault(1.0), (FaultMode::Abort, 0));
        assert_eq!(decode_fault(1.99), (FaultMode::Abort, 0));
        assert_eq!(decode_fault(2.0), (FaultMode::Exit, 0));
        assert_eq!(decode_fault(2.42), (FaultMode::Exit, 42));
        assert_eq!(decode_fault(2.99), (FaultMode::Exit, 99));
        assert_eq!(decode_fault(3.0), (FaultMode::Hang, 0));
        assert_eq!(decode_fault(3.99), (FaultMode::Hang, 0));
        assert_eq!(decode_fault(4.0), (FaultMode::Error, 0));
        assert_eq!(decode_fault(4.99), (FaultMode::Error, 0));
        assert_eq!(decode_fault(5.0), (FaultMode::RtAlloc, 0));
        assert_eq!(decode_fault(5.99), (FaultMode::RtAlloc, 0));
        assert_eq!(decode_fault(6.0), (FaultMode::BadTime, 0));
        assert_eq!(decode_fault(6.99), (FaultMode::BadTime, 0));
        assert_eq!(decode_fault(7.0), (FaultMode::Invalid, 0));
        assert_eq!(decode_fault(7.99), (FaultMode::Invalid, 0));
        assert_eq!(decode_fault(8.0), (FaultMode::Invalid, 0));
        // Out-of-domain plain values clamp deterministically.
        assert_eq!(decode_fault(-1.0).0, FaultMode::None);
        assert_eq!(decode_fault(9.0).0, FaultMode::PermissionDenied);
        assert_eq!(decode_fault(8.5).0, FaultMode::PermissionDenied);
        assert_eq!(decode_fault(9.5).0, FaultMode::Invalid);
    }

    /// The unarmed default is pure pass-through — `out == in`
    /// bitwise, status `Continue`.
    #[test]
    fn unarmed_block_is_pass_through() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8], vec![-0.5; 8]];
        let mut output = [vec![0.0_f32; 8], vec![0.0; 8]];
        let result = run_block(&mut processor, &input, &mut output, &[]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(output[0], input[0]);
        assert_eq!(output[1], input[1]);
    }

    /// An explicit `none` arming event (plain `0.0` → normalized
    /// `0.0`) keeps the block inert — pass-through, `Continue`.
    #[test]
    fn none_mode_event_stays_inert() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8]];
        let mut output = [vec![0.0_f32; 8]];
        let result = run_block(&mut processor, &input, &mut output, &[fault_event(0.0)]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(output[0], input[0]);
    }

    /// The `error` mode returns `ProcessStatus::Error` — a defined
    /// rejection the host observes as a failed result, not a crash.
    /// Safe in-process: it never diverges.
    #[test]
    fn error_mode_returns_process_error() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8]];
        let mut output = [vec![0.0_f32; 8]];
        // plain 4.0 → normalized 0.5 → `error`.
        let result = run_block(&mut processor, &input, &mut output, &[fault_event(0.5)]);
        assert_eq!(result.status, ProcessStatus::Error);
    }

    /// `rt_alloc` allocates inside `process()` and writes the heap
    /// byte (`200.0` = `f32::from(0xC8)` — `RT_ALLOC_FILL`) into
    /// `output[0][0]` — the sample proves the allocation round-trip
    /// ran. The rest of the block stays pass-through.
    #[test]
    fn alloc_fault_marks_armed_block() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8], vec![-0.5; 8]];
        let mut output = [vec![0.0_f32; 8], vec![0.0; 8]];
        // plain 5.0 → normalized 0.625 → `rt_alloc`.
        let result = run_block(&mut processor, &input, &mut output, &[fault_event(0.625)]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(output[0][0], f32::from(RT_ALLOC_FILL));
        assert_eq!(output[0][1..], input[0][1..]);
        assert_eq!(output[1], input[1]);
    }

    /// `bad_time` returns `Continue` with `TAIL_INFINITE` — the
    /// zero-tail fixture's timing lie surfaces on the neutral
    /// `tail_frames` a host reads back.
    #[test]
    fn bad_time_mode_claims_infinite_tail() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8]];
        let mut output = [vec![0.0_f32; 8]];
        // plain 6.0 → normalized 0.75 → `bad_time`.
        let result = run_block(&mut processor, &input, &mut output, &[fault_event(0.75)]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(result.tail_frames, ProcessResult::TAIL_INFINITE);
    }

    /// `invalid` fills every output sample with NaN — the invalid
    /// audio state the host oracle detects on the delivered samples.
    #[test]
    fn invalid_mode_fills_nan_outputs() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8], vec![-0.5; 8]];
        let mut output = [vec![0.0_f32; 8], vec![0.0; 8]];
        // plain 7.0 → normalized 0.875 → `invalid`.
        let result = run_block(&mut processor, &input, &mut output, &[fault_event(0.875)]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert!(output[0].iter().all(|s| s.is_nan()));
        assert!(output[1].iter().all(|s| s.is_nan()));
    }

    /// The armed modes persist until disarmed: after `invalid`, a
    /// `none` event restores pure pass-through — the fault mode's
    /// recovery half.
    #[test]
    fn disarm_restores_pass_through() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8]];
        let mut output = [vec![0.0_f32; 8]];
        // plain 7.0 → normalized 0.875 → `invalid`.
        run_block(&mut processor, &input, &mut output, &[fault_event(0.875)]);
        // plain 0.0 → normalized 0.0 → `none`.
        let result = run_block(&mut processor, &input, &mut output, &[fault_event(0.0)]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(output[0], input[0]);
    }

    /// RT proof: the unarmed/`none` path never allocates — the armed
    /// `rt_alloc` path is the deliberate violation; the inert law is
    /// untouched. Views and the event list are built outside the
    /// `assert_no_alloc` window so only `process()` itself is
    /// measured (the `rt_` name selects this for `mise run test-rt`).
    #[test]
    fn rt_unarmed_block_is_alloc_free() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8], vec![-0.5; 8]];
        let mut output = [vec![0.0_f32; 8], vec![0.0; 8]];
        let in_views: Vec<_> = input.iter().map(|c| &c[..]).collect();
        let inputs = [PlanarBufferView::new(&in_views).unwrap()];
        let mut out_views: Vec<_> = output.iter_mut().map(|c| &mut c[..]).collect();
        let mut outputs = [PlanarBufferViewMut::new(&mut out_views).unwrap()];
        let events = [fault_event(0.0)];
        let list = EventList::new(&events, 8).unwrap();
        let mut context = ProcessContext::new();
        assert_no_alloc::assert_no_alloc(|| {
            processor.process(&inputs, &mut outputs, list, None, &mut context)
        });
    }

    /// Foreign parameter ids never arm the fault — the armed value
    /// stays `none` and the block stays inert.
    #[test]
    fn foreign_param_events_do_not_arm() {
        let mut processor = TestFaultProcessor::new();
        let input = [vec![0.25_f32; 8]];
        let mut output = [vec![0.0_f32; 8]];
        let foreign = Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(9),
                value: ParamValue::new(1.0).unwrap(),
            }),
        );
        let result = run_block(&mut processor, &input, &mut output, &[foreign]);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(output[0], input[0]);
    }
}
