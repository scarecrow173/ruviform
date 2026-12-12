//! CLAP layout changes through RFDP v1, only while deactivated.

use std::cell::Cell;
use std::ffi::CStr;
use std::io::{Read, Write};

use clack_common::events::UnknownEvent;
use clack_common::events::io::{InputEvents, OutputEvents};
use clack_common::plugin::features;
use clack_common::stream::{InputStream, OutputStream};
use clack_common::utils::{ClapId, Cookie};
use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts,
    PluginAudioPortsImpl,
};
use clack_extensions::params::{
    HostParams, ParamClearFlags, ParamDisplayWriter, ParamInfoFlags, ParamInfoWriter,
    ParamRescanFlags, PluginAudioProcessorParams, PluginMainThreadParams, PluginParams,
};
use clack_extensions::state::{PluginState, PluginStateImpl};
use clack_plugin::entry::DefaultPluginFactory;
use clack_plugin::extensions::PluginExtensions;
use clack_plugin::host::{HostAudioProcessorHandle, HostMainThreadHandle, HostSharedHandle};
use clack_plugin::plugin::{
    Plugin, PluginAudioProcessor, PluginDescriptor, PluginError, PluginMainThread, PluginShared,
};
use clack_plugin::process::{Audio, Events, PluginAudioConfiguration, Process, ProcessStatus};
use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
use ruviform_plugin_core::{Event, EventKind, ParamFlags, ParamId, ParamInfo, ParamQuantization};

use crate::block::{self, BlockScratch, BlockViews, ParamMirror};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Layout {
    A = 1,
    B = 2,
    C = 3,
}

impl Layout {
    fn decode(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [b'R', b'F', b'D', b'P', 1, 1, 0] => Some(Self::A),
            [b'R', b'F', b'D', b'P', 1, 2, 0] => Some(Self::B),
            [b'R', b'F', b'D', b'P', 1, 3, 0] => Some(Self::C),
            _ => None,
        }
    }

    const fn encode(self) -> [u8; 7] {
        [b'R', b'F', b'D', b'P', 1, self as u8, 0]
    }

    const fn ids(self) -> &'static [usize] {
        match self {
            Self::A => &[0, 1],
            Self::B => &[0, 2],
            Self::C => &[0, 1, 2],
        }
    }

    fn translate(self, event: &UnknownEvent) -> Option<Event> {
        self.ids()
            .iter()
            .find_map(|&id| block::translate_param_event(event, &PARAMS[id]))
    }
}

const PARAMS: [ParamInfo; 3] = [
    parameter(0, "Gain", 1.0),
    parameter(1, "Removable", 0.0),
    parameter(2, "Removable", 0.0),
];

const fn parameter(id: u32, name: &'static str, default_value: f64) -> ParamInfo {
    ParamInfo {
        id: ParamId(id),
        name,
        unit: "",
        min_value: 0.0,
        max_value: 1.0,
        default_value,
        flags: ParamFlags::AUTOMATABLE,
        quantization: Some(ParamQuantization::Continuous),
    }
}

pub(crate) struct Shared {
    values: [ParamMirror; 3],
}

impl PluginShared<'_> for Shared {}

impl Shared {
    fn apply(&self, event: &Event) {
        if let EventKind::ParamValue(change) = event.kind() {
            self.values[change.param_id.0 as usize].store(change.value.get());
        }
    }

    fn flush(&self, layout: Layout, input: &InputEvents) {
        for event in input
            .iter()
            .take(block::MAX_EVENTS_PER_BLOCK)
            .filter_map(|event| layout.translate(event))
        {
            self.apply(&event);
        }
    }

    fn multiplier(&self) -> f32 {
        // Same-name controls have different observable effects on PCM.
        #[expect(clippy::cast_possible_truncation)]
        let gain = (self.values[0].load()
            + 2.0 * self.values[1].load()
            + 4.0 * self.values[2].load()) as f32;
        gain
    }
}

pub(crate) struct MainThread<'a> {
    shared: &'a Shared,
    host: HostMainThreadHandle<'a>,
    active: Cell<bool>,
    layout: Cell<Layout>,
    seen: Cell<[bool; 3]>,
}

impl<'a> PluginMainThread<'a, Shared> for MainThread<'a> {}

impl MainThread<'_> {
    fn param_index(&self, id: ClapId) -> Option<usize> {
        let id = id.get() as usize;
        self.layout.get().ids().contains(&id).then_some(id)
    }

    fn change_layout(&self, next: Layout) -> Result<(), PluginError> {
        let previous = self.layout.get();
        if next == previous {
            return Ok(());
        }
        if self.active.get() {
            self.host.request_restart();
            return Err(PluginError::Message(
                "RFDP layout change requires deactivation",
            ));
        }

        self.layout.set(next);
        let params = self.host.get_extension::<HostParams>();
        let mut seen = self.seen.get();
        for (id, param) in PARAMS.iter().enumerate() {
            let present = next.ids().contains(&id);
            if previous.ids().contains(&id) != present {
                self.shared.values[id].store(param.default_value);
                if seen[id]
                    && let Some(params) = params
                {
                    params.clear(&self.host, ClapId::new(param.id.0), ParamClearFlags::ALL);
                }
                seen[id] |= present;
            }
        }
        self.seen.set(seen);
        if let Some(params) = params {
            params.rescan(&self.host, ParamRescanFlags::ALL);
        }
        Ok(())
    }
}

pub(crate) struct AudioProcessor<'a> {
    shared: &'a Shared,
    layout: Layout,
    max_frames: u32,
    scratch: BlockScratch,
}

pub(crate) struct TestDynamicClapPlugin;

impl Plugin for TestDynamicClapPlugin {
    type AudioProcessor<'a> = AudioProcessor<'a>;
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&Shared>) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginParams>()
            .register::<PluginState>();
    }
}

impl DefaultPluginFactory for TestDynamicClapPlugin {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new(
            "org.ruviform-test.clap-test-dynamic-params",
            "test_dynamic_params",
        )
        .with_vendor("Ruviform Test")
        .with_version("0.0.0")
        .with_features([features::AUDIO_EFFECT, features::STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<Shared, PluginError> {
        Ok(Shared {
            values: PARAMS.map(|param| ParamMirror::new(param.default_value)),
        })
    }

    fn new_main_thread<'a>(
        host: HostMainThreadHandle<'a>,
        shared: &'a Shared,
    ) -> Result<MainThread<'a>, PluginError> {
        Ok(MainThread {
            shared,
            host,
            active: Cell::new(false),
            layout: Cell::new(Layout::A),
            seen: Cell::new([true, true, false]),
        })
    }
}

impl PluginAudioPortsImpl for MainThread<'_> {
    fn count(&self, _is_input: bool) -> u32 {
        1
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if index == 0 {
            writer.set(&AudioPortInfo {
                id: ClapId::new(0),
                name: if is_input { b"Audio In" } else { b"Audio Out" },
                channel_count: 2,
                flags: AudioPortFlags::IS_MAIN,
                port_type: Some(AudioPortType::STEREO),
                in_place_pair: Some(ClapId::new(0)),
            });
        }
    }
}

impl PluginMainThreadParams for MainThread<'_> {
    fn count(&self) -> u32 {
        u32::try_from(self.layout.get().ids().len()).unwrap_or(0)
    }

    fn get_info(&self, index: u32, writer: &mut ParamInfoWriter) {
        if let Some(&id) = self.layout.get().ids().get(index as usize) {
            let param = &PARAMS[id];
            writer.set(&clack_extensions::params::ParamInfo {
                id: ClapId::new(param.id.0),
                flags: ParamInfoFlags::IS_AUTOMATABLE | ParamInfoFlags::REQUIRES_PROCESS,
                cookie: Cookie::empty(),
                name: param.name.as_bytes(),
                module: b"",
                min_value: param.min_value,
                max_value: param.max_value,
                default_value: param.default_value,
            });
        }
    }

    fn get_value(&self, id: ClapId) -> Option<f64> {
        Some(self.shared.values[self.param_index(id)?].load())
    }

    fn value_to_text(
        &self,
        id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> std::fmt::Result {
        use std::fmt::Write as _;
        self.param_index(id).ok_or(std::fmt::Error)?;
        write!(writer, "{value}")
    }

    fn text_to_value(&self, id: ClapId, text: &CStr) -> Option<f64> {
        self.param_index(id)?;
        let value: f64 = text.to_str().ok()?.parse().ok()?;
        value.is_finite().then(|| value.clamp(0.0, 1.0))
    }

    fn flush(&self, input: &InputEvents, _output: &mut OutputEvents) {
        self.shared.flush(self.layout.get(), input);
    }
}

impl PluginStateImpl for MainThread<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        output
            .write_all(&self.layout.get().encode())
            .map_err(|_| PluginError::Message("RFDP save failed"))
    }

    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        let mut bytes = [0; 7];
        input
            .read_exact(&mut bytes)
            .map_err(|_| PluginError::Message("RFDP read failed"))?;
        let mut tail = [0; 1];
        if input
            .read(&mut tail)
            .map_err(|_| PluginError::Message("RFDP read failed"))?
            != 0
        {
            return Err(PluginError::Message("RFDP trailing bytes"));
        }
        let layout = Layout::decode(&bytes).ok_or(PluginError::Message("invalid RFDP state"))?;
        self.change_layout(layout)
    }
}

impl PluginAudioProcessorParams for AudioProcessor<'_> {
    fn flush(&mut self, input: &InputEvents, _output: &mut OutputEvents) {
        self.shared.flush(self.layout, input);
    }
}

impl<'a> PluginAudioProcessor<'a, Shared, MainThread<'a>> for AudioProcessor<'a> {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        main: &MainThread<'a>,
        shared: &'a Shared,
        config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        let config = block::to_process_config(&config)?;
        let scratch = BlockScratch::new(block::MAX_CHANNELS, block::MAX_EVENTS_PER_BLOCK);
        main.active.set(true);
        Ok(Self {
            shared,
            layout: main.layout.get(),
            max_frames: config.max_frames(),
            scratch,
        })
    }

    fn deactivate(self, main: &MainThread<'a>) {
        main.active.set(false);
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        let frames = audio.frames_count();
        if frames > self.max_frames {
            return Err(PluginError::Message("frames exceed negotiated maximum"));
        }
        let mut views = match audio.port_pair(0) {
            Some(mut pair) => {
                block::build_block_views(&mut pair, &mut self.scratch, self.max_frames)?
            }
            None => BlockViews::empty(),
        };
        let mut channels: [&mut [f32]; block::MAX_CHANNELS] = [&mut [], &mut []];
        let (input, mut output) = block::planar_views(&mut views, &mut channels)?;
        let layout = self.layout;
        let events = block::translate_events(events.input, &mut self.scratch, frames, |event| {
            layout.translate(event)
        })?;
        let mut cursor = 0;
        for event in events.as_slice() {
            let offset = event.frame_offset() as usize;
            render(
                &input,
                &mut output,
                cursor,
                offset,
                self.shared.multiplier(),
            );
            self.shared.apply(event);
            cursor = offset;
        }
        render(
            &input,
            &mut output,
            cursor,
            frames as usize,
            self.shared.multiplier(),
        );
        Ok(ProcessStatus::Continue)
    }
}

fn render(
    input: &PlanarBufferView<'_>,
    output: &mut PlanarBufferViewMut<'_>,
    start: usize,
    end: usize,
    gain: f32,
) {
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
        assert!(Layout::decode(b"RFDP\x01\x02\x00") == Some(Layout::B));
        for bad in [
            b"XFDP\x01\x02\x00".as_slice(),
            b"RFDP\x02\x02\x00",
            b"RFDP\x01\x04\x00",
            b"RFDP\x01\x02\x01",
            b"RFDP\x01\x02",
            b"RFDP\x01\x02\x00\x00",
        ] {
            assert!(Layout::decode(bad).is_none(), "{bad:?}");
        }
    }
}
