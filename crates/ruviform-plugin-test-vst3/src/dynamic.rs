//! Fault-injection fixture: post-attach removal is not a VST3 capability.

use std::cell::{Cell, RefCell};
use std::ffi::c_char;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use ruviform_plugin_core::{
    BufferView, BufferViewMut, EventKind, EventList, LifecycleState, ParamValue, PluginProcessor,
    PrepareError, ProcessConfig, ProcessContext, ProcessResult, TransportInfo,
};
use vst3::Steinberg::Vst::{
    BusDirection, BusInfo, IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentHandler,
    IComponentHandlerTrait, IComponentTrait, IEditController, IEditControllerTrait, IoMode,
    MediaType, ParameterInfo, ParameterInfo_, ProcessData, ProcessSetup, RestartFlags_,
    RoutingInfo, SpeakerArrangement, String128, TChar,
};
use vst3::Steinberg::{
    FUnknown, IBStream, IBStreamTrait, IPlugView, IPluginBaseTrait, TBool, TUID, kInvalidArgument,
    kNotImplemented, kResultFalse, kResultOk, tresult,
};
use vst3::{Class, ComRef, uid};

use crate::block::EventScratch;
use crate::component::{TestComponent, collect_param_events};
use crate::sdk_enum_i32;
use crate::strings::copy_wstring;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Layout {
    A = 1,
    B = 2,
    C = 3,
}

impl Layout {
    const fn ids(self) -> &'static [usize] {
        match self {
            Self::A => &[0, 1],
            Self::B => &[0, 2],
            Self::C => &[0, 1, 2],
        }
    }

    fn contains(self, id: u32) -> bool {
        self.ids().contains(&(id as usize))
    }
}

/// V1 remains initialized-only. V2 explicitly selects a pre-start state
/// and, optionally, a controller that cannot authoritatively enumerate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StateMode {
    Legacy,
    Enumerated,
    Unavailable,
}

impl StateMode {
    const fn available(self) -> bool {
        !matches!(self, Self::Unavailable)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FixtureState {
    layout: Layout,
    mode: StateMode,
}

impl FixtureState {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let [b'R', b'F', b'D', b'P', version, layout, flag] = bytes else {
            return None;
        };
        let layout = match layout {
            1 => Layout::A,
            2 => Layout::B,
            3 => Layout::C,
            _ => return None,
        };
        let mode = match (version, flag) {
            (1, 0) => StateMode::Legacy,
            (2, 0) => StateMode::Enumerated,
            (2, 1) => StateMode::Unavailable,
            _ => return None,
        };
        Some(Self { layout, mode })
    }

    const fn encode(self) -> [u8; 7] {
        let (version, flag) = match self.mode {
            StateMode::Legacy => (1, 0),
            StateMode::Enumerated => (2, 0),
            StateMode::Unavailable => (2, 1),
        };
        [b'R', b'F', b'D', b'P', version, self.layout as u8, flag]
    }

    const fn permits(self, lifecycle: LifecycleState) -> bool {
        match self.mode {
            StateMode::Legacy => matches!(lifecycle, LifecycleState::Initialized),
            StateMode::Enumerated | StateMode::Unavailable => {
                matches!(
                    lifecycle,
                    LifecycleState::Initialized | LifecycleState::Activated
                )
            }
        }
    }
}

const NAMES: [&str; 3] = ["Gain", "Removable", "Removable"];
const DEFAULTS: [f64; 3] = [1.0, 0.0, 0.0];

struct Parameters {
    layout: Cell<Layout>,
    mode: Cell<StateMode>,
    values: [AtomicU64; 3],
}

impl Parameters {
    fn set(&self, id: usize, value: f64) {
        self.values[id].store(value.to_bits(), Ordering::Release);
    }

    fn get(&self, id: usize) -> f64 {
        f64::from_bits(self.values[id].load(Ordering::Acquire))
    }

    fn state(&self) -> FixtureState {
        FixtureState {
            layout: self.layout.get(),
            mode: self.mode.get(),
        }
    }

    fn change_state(&self, next: FixtureState) -> bool {
        let previous = self.layout.replace(next.layout);
        let mode_changed = self.mode.replace(next.mode).available() != next.mode.available();
        let next = next.layout;
        for (id, default) in DEFAULTS.into_iter().enumerate() {
            if previous.ids().contains(&id) != next.ids().contains(&id) {
                self.set(id, default);
            }
        }
        previous != next || mode_changed
    }

    fn multiplier(&self) -> f32 {
        #[expect(clippy::cast_possible_truncation)]
        let gain = (self.get(0) + 2.0 * self.get(1) + 4.0 * self.get(2)) as f32;
        gain
    }
}

pub(crate) struct TestDynamicComponent {
    inner: TestComponent<DynamicProcessor>,
    params: Rc<Parameters>,
    events: Rc<RefCell<EventScratch>>,
    queue: RefCell<EventScratch>,
    handler: Cell<*mut IComponentHandler>,
}

impl TestDynamicComponent {
    pub(crate) const CID: TUID = uid(0x3270_B3E5, 0x9580_4814, 0xAB39_4234, 0xCF07_8D0C);

    pub(crate) fn new() -> Self {
        let params = Rc::new(Parameters {
            layout: Cell::new(Layout::A),
            mode: Cell::new(StateMode::Legacy),
            values: DEFAULTS.map(|value| AtomicU64::new(value.to_bits())),
        });
        let mut events = EventScratch::empty();
        events.configure();
        let events = Rc::new(RefCell::new(events));
        let mut queue = EventScratch::empty();
        queue.configure();
        Self {
            inner: TestComponent::with(
                Self::CID,
                ruviform_plugin_core::ParamId(0),
                DynamicProcessor {
                    params: Rc::clone(&params),
                    events: Rc::clone(&events),
                },
            ),
            params,
            events,
            queue: RefCell::new(queue),
            handler: Cell::new(ptr::null_mut()),
        }
    }
}

impl Class for TestDynamicComponent {
    type Interfaces = (IComponent, IAudioProcessor, IEditController);
}

impl IPluginBaseTrait for TestDynamicComponent {
    #[expect(unsafe_code)]
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        // SAFETY: the shared shell receives the original ABI arguments.
        unsafe { self.inner.initialize(context) }
    }

    #[expect(unsafe_code)]
    unsafe fn terminate(&self) -> tresult {
        // SAFETY: the shared shell owns the instance lifecycle.
        let result = unsafe { self.inner.terminate() };
        if result == kResultOk {
            self.handler.set(ptr::null_mut());
        }
        result
    }
}

#[expect(unsafe_code)]
impl IComponentTrait for TestDynamicComponent {
    unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.getControllerClassId(id) }
    }

    unsafe fn setIoMode(&self, mode: IoMode) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.setIoMode(mode) }
    }

    unsafe fn getBusCount(&self, media: MediaType, direction: BusDirection) -> i32 {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.getBusCount(media, direction) }
    }

    unsafe fn getBusInfo(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: i32,
        bus: *mut BusInfo,
    ) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.getBusInfo(media, direction, index, bus) }
    }

    unsafe fn getRoutingInfo(&self, input: *mut RoutingInfo, output: *mut RoutingInfo) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.getRoutingInfo(input, output) }
    }

    unsafe fn activateBus(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: i32,
        state: TBool,
    ) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.activateBus(media, direction, index, state) }
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.setActive(state) }
    }

    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        let lifecycle = self.inner.lifecycle_state();
        if !matches!(
            lifecycle,
            LifecycleState::Initialized | LifecycleState::Activated
        ) {
            return kResultFalse;
        }
        // SAFETY: the host owns the stream for this call.
        let Some(stream) = (unsafe { ComRef::from_raw(stream) }) else {
            return kInvalidArgument;
        };
        let mut bytes = [0_u8; 8];
        let mut filled = 0;
        while filled < bytes.len() {
            let mut got = 0;
            let remaining = &mut bytes[filled..];
            let requested = i32::try_from(remaining.len()).unwrap_or(8);
            // SAFETY: remaining is a writable buffer of the requested size.
            let result =
                unsafe { stream.read(remaining.as_mut_ptr().cast(), requested, &raw mut got) };
            if result != kResultOk || !(0..=requested).contains(&got) {
                return kResultFalse;
            }
            if got == 0 {
                break;
            }
            filled += usize::try_from(got).unwrap_or(0);
        }
        let Some(next) = FixtureState::decode(&bytes[..filled]) else {
            return kResultFalse;
        };
        if !next.permits(lifecycle) {
            return kResultFalse;
        }
        if self.params.change_state(next) {
            // SAFETY: the installed handler is borrowed for the component lifetime.
            if let Some(handler) = unsafe { ComRef::from_raw(self.handler.get()) } {
                // The host may refuse the title restart. The fixture's layout has
                // already changed; explicit enumeration is still required.
                let _ = unsafe { handler.restartComponent(RestartFlags_::kParamTitlesChanged) };
            }
        }
        kResultOk
    }

    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host owns the stream for this call.
        let Some(stream) = (unsafe { ComRef::from_raw(stream) }) else {
            return kInvalidArgument;
        };
        let mut bytes = self.params.state().encode();
        let mut written = 0;
        while written < bytes.len() {
            let remaining = &mut bytes[written..];
            let requested = i32::try_from(remaining.len()).unwrap_or(7);
            let mut got = 0;
            // SAFETY: remaining is a readable buffer of the requested size.
            let result =
                unsafe { stream.write(remaining.as_mut_ptr().cast(), requested, &raw mut got) };
            if result != kResultOk || !(1..=requested).contains(&got) {
                return kResultFalse;
            }
            written += usize::try_from(got).unwrap_or(0);
        }
        kResultOk
    }
}

#[expect(unsafe_code)]
impl IAudioProcessorTrait for TestDynamicComponent {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        num_ins: i32,
        outputs: *mut SpeakerArrangement,
        num_outs: i32,
    ) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe {
            self.inner
                .setBusArrangements(inputs, num_ins, outputs, num_outs)
        }
    }

    unsafe fn getBusArrangement(
        &self,
        dir: BusDirection,
        index: i32,
        arr: *mut SpeakerArrangement,
    ) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.getBusArrangement(dir, index, arr) }
    }

    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.canProcessSampleSize(size) }
    }

    unsafe fn getLatencySamples(&self) -> u32 {
        0
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.setupProcessing(setup) }
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        // SAFETY: forward caller-provided ABI arguments unchanged.
        unsafe { self.inner.setProcessing(state) }
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: VST3 supplies a live ProcessData for this callback.
        let Some(data) = (unsafe { data.as_ref() }) else {
            return kInvalidArgument;
        };
        let Ok(frames) = usize::try_from(data.numSamples) else {
            return kInvalidArgument;
        };
        let (Ok(mut queue), Ok(mut events)) =
            (self.queue.try_borrow_mut(), self.events.try_borrow_mut())
        else {
            return kResultFalse;
        };
        events.clear();
        for &id in self.params.layout.get().ids() {
            // SAFETY: inputParameterChanges is borrowed only for this callback.
            unsafe {
                collect_param_events(
                    data.inputParameterChanges,
                    frames,
                    ruviform_plugin_core::ParamId(u32::try_from(id).unwrap_or(0)),
                    &mut queue,
                );
            }
            for event in queue.as_slice() {
                if !events.push(*event) {
                    break;
                }
            }
        }
        events.sort();
        drop(events);

        // The shared audio shell normally translates just one parameter id.
        // Give it the original buses but hand the merged event list to DSP once.
        let mut block = ProcessData {
            inputParameterChanges: ptr::null_mut(),
            ..*data
        };
        // SAFETY: block preserves the original pointers and callback lifetime.
        unsafe { self.inner.process(&raw mut block) }
    }

    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

#[expect(unsafe_code)]
impl IEditControllerTrait for TestDynamicComponent {
    unsafe fn setComponentState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the component and controller are the same object.
        unsafe { IComponentTrait::setState(self, stream) }
    }

    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the component and controller are the same object.
        unsafe { IComponentTrait::setState(self, stream) }
    }

    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the component and controller are the same object.
        unsafe { IComponentTrait::getState(self, stream) }
    }

    unsafe fn getParameterCount(&self) -> i32 {
        i32::try_from(self.params.layout.get().ids().len()).unwrap_or(0)
    }

    unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
        let Some(id) = usize::try_from(index)
            .ok()
            .and_then(|i| self.params.layout.get().ids().get(i))
        else {
            return kInvalidArgument;
        };
        // Keep the reported row count, but decline the final valid row
        // in the explicit unavailable state. The entire scan must fail;
        // a describable prefix is not an authoritative current table.
        if !self.params.mode.get().available()
            && usize::try_from(index).ok() == Some(self.params.layout.get().ids().len() - 1)
        {
            return kResultFalse;
        }
        // SAFETY: VST3 supplies a writable ParameterInfo out-parameter.
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        info.id = u32::try_from(*id).unwrap_or(0);
        copy_wstring(NAMES[*id], &mut info.title);
        copy_wstring(NAMES[*id], &mut info.shortTitle);
        copy_wstring("", &mut info.units);
        info.stepCount = 0;
        info.defaultNormalizedValue = DEFAULTS[*id];
        info.unitId = 0;
        info.flags = sdk_enum_i32(ParameterInfo_::ParameterFlags_::kCanAutomate);
        kResultOk
    }

    unsafe fn getParamStringByValue(&self, _id: u32, _value: f64, _out: *mut String128) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamValueByString(&self, _id: u32, _text: *mut TChar, _out: *mut f64) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, id: u32, value: f64) -> f64 {
        if self.params.layout.get().contains(id) {
            ParamValue::new(value).map_or(0.0, ParamValue::get)
        } else {
            0.0
        }
    }

    unsafe fn plainParamToNormalized(&self, id: u32, value: f64) -> f64 {
        // SAFETY: the fixture uses the same unit interval in both domains.
        unsafe { self.normalizedParamToPlain(id, value) }
    }

    unsafe fn getParamNormalized(&self, id: u32) -> f64 {
        if self.params.layout.get().contains(id) {
            self.params.get(id as usize)
        } else {
            0.0
        }
    }

    unsafe fn setParamNormalized(&self, id: u32, value: f64) -> tresult {
        if !self.params.layout.get().contains(id) || !(0.0..=1.0).contains(&value) {
            return kInvalidArgument;
        }
        self.params.set(id as usize, value);
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        self.handler.set(handler);
        kResultOk
    }

    unsafe fn createView(&self, _name: *const c_char) -> *mut IPlugView {
        ptr::null_mut()
    }
}

struct DynamicProcessor {
    params: Rc<Parameters>,
    events: Rc<RefCell<EventScratch>>,
}

impl PluginProcessor for DynamicProcessor {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I: BufferView, O: BufferViewMut>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult {
        let events = self.events.borrow();
        let mut cursor = 0;
        for event in events.as_slice() {
            let offset = event.frame_offset() as usize;
            render(inputs, outputs, cursor, offset, self.params.multiplier());
            if let EventKind::ParamValue(change) = event.kind() {
                self.params
                    .set(change.param_id.0 as usize, change.value.get());
            }
            cursor = offset;
        }
        render(
            inputs,
            outputs,
            cursor,
            usize::MAX,
            self.params.multiplier(),
        );
        ProcessResult::CONTINUE
    }
}

fn render<I: BufferView, O: BufferViewMut>(
    inputs: &[I],
    outputs: &mut [O],
    start: usize,
    end: usize,
    gain: f32,
) {
    let Some((input, output)) = inputs.first().zip(outputs.first_mut()) else {
        return;
    };
    for channel in 0..input.channels().min(output.channels()) {
        if let (Some(src), Some(dst)) = (input.channel(channel), output.channel_mut(channel)) {
            let end = end.min(src.len()).min(dst.len());
            if start < end {
                for (dst, src) in dst[start..end].iter_mut().zip(&src[start..end]) {
                    *dst = *src * gain;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_blob_rejects_malformed_and_failure_mode() {
        assert!(
            FixtureState::decode(b"RFDP\x01\x02\x00")
                == Some(FixtureState {
                    layout: Layout::B,
                    mode: StateMode::Legacy,
                })
        );
        for bad in [
            b"XFDP\x01\x02\x00".as_slice(),
            b"RFDP\x03\x02\x00",
            b"RFDP\x02\x02\x02",
            b"RFDP\x02\x04\x01",
            b"RFDP\x01\x04\x00",
            b"RFDP\x01\x02\x01",
            b"RFDP\x01\x02",
            b"RFDP\x01\x02\x00\x00",
        ] {
            assert!(FixtureState::decode(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn all_versioned_state_blobs_round_trip_and_respect_pre_start_scope() {
        for (version, flag, mode) in [
            (1, 0, StateMode::Legacy),
            (2, 0, StateMode::Enumerated),
            (2, 1, StateMode::Unavailable),
        ] {
            for layout in [Layout::A, Layout::B, Layout::C] {
                let expected = [b'R', b'F', b'D', b'P', version, layout as u8, flag];
                let decoded = FixtureState::decode(&expected).unwrap();
                assert!(decoded == (FixtureState { layout, mode }));
                assert_eq!(decoded.encode(), expected);
                assert!(decoded.permits(LifecycleState::Initialized));
                assert_eq!(
                    decoded.permits(LifecycleState::Activated),
                    mode != StateMode::Legacy
                );
                assert!(!decoded.permits(LifecycleState::Processing));
            }
        }
    }
}
