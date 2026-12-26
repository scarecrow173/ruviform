//! The `test_instrument` CLAP fixture — a deterministic,
//! allocation-free polyphonic test voice plus a transport-clock
//! click oracle (Issue #630 `test_instrument` slice).
//!
//! ## Voice law
//!
//! Identical to the VST3 `test_instrument` fixture's law — up to
//! [`MAX_VOICES`] voices render a triangle wave at
//! `440 Hz * 2^((key - 69) / 12)`; phase is a `u64` Q32.32
//! accumulator; `NoteOn` (velocity `0` follows the MIDI 1.0
//! running-status convention and behaves as note-off) retriggers the
//! same-key voice, else takes the first inactive voice, else steals
//! the oldest. `NoteOff` starts a fixed [`RELEASE_FRAMES`]-frame
//! linear release. `ControlChange` 7 sets master volume and CC 1
//! sets tremolo depth (canonical `u32` scale-to-max); every other
//! controller and pitch-bend/pressure/program event is a defined
//! no-op. Channel, port and note-id targeting are ignored — the
//! fixture is channel-agnostic.
//!
//! ## Mix law
//!
//! `out[c][n] = voice * gain * volume * tremolo + click[n]` where
//! `voice = Σ triangle(phase_v) * velocity_v * envelope_v` — a 4 Hz
//! triangle LFO scaled by the CC 1 depth, written identically to
//! every output channel (mono instrument → dual mono).
//!
//! ## Transport click law
//!
//! While the CLAP `Process::transport` snapshot reports playing
//! **and** carries beats timeline + tempo, the fixture emits a
//! single-sample impulse of amplitude `CLICK_AMP * volume` at every
//! quarter-note beat boundary inside the block. CLAP transport
//! carries no PPQN, so this fixture fixes [`CLAP_PPQN`] = 960 —
//! `position_ticks = round(song_pos_beats * 960)`, while the
//! fixed-point `song_pos_beats` itself converts losslessly to the
//! exact beat position the scheduler prefers.
//! `bpm_milli = round(tempo * 1000)`. Beat→frame conversion is the
//! same exact `i128` ceiling division the VST3 fixture uses; each
//! block derives clicks from its own snapshot, so loop/seek/chase
//! are exercised purely through delivered transport state.
//!
//! The DSP, voice law and click law are this fixture's own
//! (independent of every production adapter); only the `clack-*`
//! binding layer and the neutral contracts are shared.

use core::fmt::Write as _;
use std::ffi::CStr;

use clack_common::events::io::{InputEvents, OutputEvents};
use clack_common::plugin::features;
use clack_common::utils::{ClapId, Cookie};
use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts,
    PluginAudioPortsImpl,
};
use clack_extensions::note_ports::{
    NoteDialect, NoteDialects, NotePortInfo, NotePortInfoWriter, PluginNotePorts,
    PluginNotePortsImpl,
};
use clack_extensions::params::{
    ParamDisplayWriter, ParamInfoFlags, ParamInfoWriter, PluginAudioProcessorParams,
    PluginMainThreadParams, PluginParams,
};
use clack_plugin::extensions::PluginExtensions;
use clack_plugin::host::{HostAudioProcessorHandle, HostMainThreadHandle, HostSharedHandle};
use clack_plugin::plugin::{
    Plugin, PluginAudioProcessor, PluginDescriptor, PluginError, PluginMainThread, PluginShared,
};
use clack_plugin::process::{
    Audio, Events, PluginAudioConfiguration, Process, ProcessStatus as ClapProcessStatus,
};

use ruviform_plugin_core::{
    EventKind, LifecycleEvent, PluginProcessor, ProcessConfig, ProcessContext,
};

use crate::block::{self, AtomicLifecycle, BlockScratch, BlockViews, ParamMirror};
use crate::gain::GAIN_PARAM;
use crate::instrument_core::TestInstrumentCore;

// ---------------------------------------------------------------------------
// Instance state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoteProbe {
    Legacy,
    Native,
    MidiOnly { input: bool },
}

/// Plugin-wide, thread-safe state (`[thread-safe]` in the CLAP model):
/// the shared lifecycle machine and the gain parameter mirror —
/// the same shape `test_gain` uses.
pub(crate) struct TestInstrumentShared {
    probe_midi2: bool,
    probe_report_order: bool,
    note_probe: Option<NoteProbe>,
    /// The neutral lifecycle state machine, shared across threads.
    lifecycle: AtomicLifecycle,
    /// The gain parameter's current plain value, mirrored for the
    /// main-thread `params` extension.
    gain_mirror: ParamMirror,
}

impl PluginShared<'_> for TestInstrumentShared {}

impl TestInstrumentShared {
    /// The `plugin.init` hook's fallible core.
    ///
    /// **RT contract:** non-RT only — runs at instance creation.
    ///
    /// # Errors
    ///
    /// `PluginError::Message` — the lifecycle machine rejected
    /// `Initialize` (a re-init host protocol violation).
    fn initialize() -> Result<Self, PluginError> {
        let shared = Self {
            probe_midi2: false,
            probe_report_order: false,
            note_probe: None,
            lifecycle: AtomicLifecycle::new(),
            gain_mirror: ParamMirror::new(GAIN_PARAM.default_value),
        };
        shared
            .lifecycle
            .transition(LifecycleEvent::Initialize)
            .map_err(|_| PluginError::Message("init outside Created state"))?;
        Ok(shared)
    }

    /// The `plugin.destroy` transition — invoked from [`Drop`].
    fn destroy(&self) {
        let _ = self.lifecycle.transition(LifecycleEvent::Destroy);
    }
}

impl Drop for TestInstrumentShared {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// The plugin's main-thread object (`[main-thread]`): audio-port and
/// parameter metadata live here.
pub(crate) struct TestInstrumentMainThread<'a> {
    shared: &'a TestInstrumentShared,
}

impl<'a> PluginMainThread<'a, TestInstrumentShared> for TestInstrumentMainThread<'a> {}

/// The audio-thread object (`[audio-thread]`): owns the neutral
/// [`TestInstrumentCore`], its context and all per-block scratch.
pub(crate) struct TestInstrumentAudioProcessor<'a> {
    shared: &'a TestInstrumentShared,
    processor: TestInstrumentCore,
    context: ProcessContext,
    config: ProcessConfig,
    scratch: BlockScratch,
    active_notes: u8,
}

// ---------------------------------------------------------------------------
// Plugin type + factory
// ---------------------------------------------------------------------------

/// The `test_instrument` plugin type — a unit struct tying the
/// associated types together.
///
/// **RT contract:** RT-suitable — `Copy` marker type.
#[derive(Copy, Clone, Debug)]
pub(crate) struct TestInstrumentClapPlugin;

impl Plugin for TestInstrumentClapPlugin {
    type AudioProcessor<'a> = TestInstrumentAudioProcessor<'a>;
    type Shared<'a> = TestInstrumentShared;
    type MainThread<'a> = TestInstrumentMainThread<'a>;

    fn declare_extensions(
        builder: &mut PluginExtensions<Self>,
        _shared: Option<&TestInstrumentShared>,
    ) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginNotePorts>()
            .register::<PluginParams>();
    }
}

impl clack_plugin::entry::DefaultPluginFactory for TestInstrumentClapPlugin {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.ruviform-test.clap-test-instrument", "test_instrument")
            .with_vendor("Ruviform Test")
            .with_version("0.0.0")
            .with_description(
                "Ruviform test-suite CLAP fixture — deterministic instrument for host verification",
            )
            .with_features([
                features::INSTRUMENT,
                features::SYNTHESIZER,
                features::STEREO,
            ])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<TestInstrumentShared, PluginError> {
        let mut shared = TestInstrumentShared::initialize()?;
        shared.probe_midi2 = std::env::var_os("RUVIFORM_RF1332_PROBE").is_some();
        shared.probe_report_order = std::env::var_os("RUVIFORM_RF1986_REPORT_ORDER").is_some();
        shared.note_probe = match std::env::var("RUVIFORM_RF2048_NATIVE").as_deref() {
            Ok("midi-in") => Some(NoteProbe::MidiOnly { input: true }),
            Ok("midi-out") => Some(NoteProbe::MidiOnly { input: false }),
            Ok(_) => Some(NoteProbe::Native),
            Err(_) => std::env::var_os("RUVIFORM_RF2052_NOTE_DIALECT").map(|_| NoteProbe::Legacy),
        };
        Ok(shared)
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        shared: &'a TestInstrumentShared,
    ) -> Result<TestInstrumentMainThread<'a>, PluginError> {
        Ok(TestInstrumentMainThread { shared })
    }
}

// ---------------------------------------------------------------------------
// Audio ports extension (main thread)
// ---------------------------------------------------------------------------

impl PluginAudioPortsImpl for TestInstrumentMainThread<'_> {
    fn count(&self, _is_input: bool) -> u32 {
        // One stereo port pair, same shape as `test_gain`: the
        // instrument is generative and ignores its input, but the
        // pair supplies the output buffers the block layer needs.
        1
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if index != 0 {
            return;
        }
        writer.set(&AudioPortInfo {
            id: ClapId::new(0),
            name: if is_input {
                b"Audio In" as &[u8]
            } else {
                b"Audio Out" as &[u8]
            },
            channel_count: 2,
            flags: AudioPortFlags::IS_MAIN,
            port_type: Some(AudioPortType::STEREO),
            in_place_pair: Some(ClapId::new(0)),
        });
    }
}

// ---------------------------------------------------------------------------
// Note ports extension (main thread)
// ---------------------------------------------------------------------------

// The L1 probe accepts exactly the raw ABI trace. No production codec is
// consulted here: a misplaced attribute, truncated value or wrong port
// yields no receipt. The return packet is not an echo.
fn probe_midi2(events: &mut Events<'_>) {
    use clack_common::events::{event_types::Midi2Event, spaces::CoreEventSpace};
    let mut input = events.input.iter();
    let Some(first) = input.next() else { return };
    let Some(CoreEventSpace::Midi(cc)) = first.as_core_event() else {
        return;
    };
    if first.header().time() != 2 || cc.port_index() != 0 || cc.data() != [0xB0, 7, 63] {
        return;
    }
    for (offset, words) in [
        (7, [0x4392_3C03, 0x8000_1234, 0, 0]),
        (8, [0x4362_3C00, 0x8000_0001, 0, 0]),
        (9, [0x40B0_0700, 0x1234_5678, 0, 0]),
        (12, [0x4382_3C00, 0, 0, 0]),
    ] {
        let Some(event) = input.next() else { return };
        let Some(CoreEventSpace::Midi2(packet)) = event.as_core_event() else {
            return;
        };
        if event.header().time() != offset || packet.port_index() != 0 || packet.data() != words {
            return;
        }
    }
    if input.next().is_some() {
        return;
    }
    let _ = events
        .output
        .try_push(Midi2Event::new(19, 0, [0x4592_3E03, 0x4000_5678, 0, 0]));
}

// Test-only real ABI report-order oracle. Two distinct exact input
// markers produce groups of MIDI2 note+attribute packets with tied
// offsets and different note identities in each block. It neither
// calls the host translation nor allocates in the audio hook.
fn probe_report_order(events: &mut Events<'_>) {
    use clack_common::events::{event_types::Midi2Event, spaces::CoreEventSpace};
    let mut input = events.input.iter();
    let Some(first) = input.next() else { return };
    let Some(CoreEventSpace::Midi(cc)) = first.as_core_event() else {
        return;
    };
    if first.header().time() != 2 || cc.port_index() != 0 || input.next().is_some() {
        return;
    }
    let (offset, keys) = match cc.data() {
        [0xB0, 7, 61] => (20, [62_u32, 63]),
        [0xB0, 7, 62] => (4, [64_u32, 65]),
        _ => return,
    };
    for key in keys {
        let packet = Midi2Event::new(offset, 0, [0x4592_0003 | (key << 8), 0x4000_5678, 0, 0]);
        let _ = events.output.try_push(packet);
    }
}

// Independent, opt-in ABI probe: inspect the actual CLAP kind and
// PCKN before any fixture-side canonical conversion. Each successfully
// executed case emits a separate raw CC receipt *after* the report
// submissions. Missing or rejected input cannot manufacture a receipt.
fn probe_note_dialect(events: &mut Events<'_>) {
    use clack_common::events::event_types::MidiEvent;
    use clack_common::events::spaces::CoreEventSpace;
    use clack_common::events::{Match, Pckn};

    let mut input = events.input.iter();
    let Some(first) = input.next() else { return };
    let Some(CoreEventSpace::Midi(cc)) = first.as_core_event() else {
        return;
    };
    let [status @ (0xB0 | 0xB2), 7, marker] = cc.data() else {
        return;
    };
    if first.header().time() != 2 || cc.port_index() != 0 {
        return;
    }
    let channel = status & 0x0f;
    let target = Pckn::new(
        Match::Specific(0),
        Match::Specific(u16::from(channel)),
        Match::Specific(60),
        Match::All,
    );
    if (50..=52).contains(&marker) {
        let Some(event) = input.next() else { return };
        if event.header().time() != 7 || input.next().is_some() {
            return;
        }
        let matches_abi = match (marker, event.as_core_event()) {
            (50, Some(CoreEventSpace::NoteOn(note))) => {
                note.pckn() == target && note.velocity().to_bits() == 1.0_f64.to_bits()
            }
            (51 | 52, Some(CoreEventSpace::NoteOff(note))) => {
                note.pckn() == target && note.velocity().to_bits() == 0.0_f64.to_bits()
            }
            _ => false,
        };
        if !matches_abi {
            return;
        }
    } else {
        if input.next().is_some() {
            return;
        }
        let ok = emit_note_dialect_report(events.output, target, channel, marker);
        if !ok {
            return;
        }
    }
    let _ = events
        .output
        .try_push(MidiEvent::new(21, 0, [0xB0, 119, marker]));
}

fn emit_note_dialect_report(
    output: &mut OutputEvents<'_>,
    target: clack_common::events::Pckn,
    channel: u8,
    marker: u8,
) -> bool {
    use clack_common::events::event_types::{
        MidiEvent, NoteChokeEvent, NoteEndEvent, NoteOffEvent, NoteOnEvent,
    };
    use clack_common::events::{Match, Pckn};
    let addressed = |id| {
        Pckn::new(
            Match::Specific(0),
            target.channel,
            Match::Specific(60),
            Match::Specific(id),
        )
    };
    match marker {
        53 | 61 => output
            .try_push(MidiEvent::new(7, 0, [0x90 | channel, 60, 127]))
            .is_ok(),
        54 => output
            .try_push(MidiEvent::new(7, 0, [0x90 | channel, 60, 0]))
            .is_ok(),
        55 => output.try_push(NoteOnEvent::new(7, target, 1.0)).is_ok(),
        56 => output.try_push(NoteOnEvent::new(7, target, 0.0)).is_ok(),
        57 => output.try_push(NoteOffEvent::new(7, target, 0.0)).is_ok(),
        58 => output
            .try_push(MidiEvent::new(7, 0, [0x80 | channel, 60, 0]))
            .is_ok(),
        // The identity-bearing reports have no common v21
        // representation. Choke here is an intentionally unsupported
        // plugin-output event; End must never become a key release.
        59 => {
            output
                .try_push(NoteOnEvent::new(7, addressed(7), 1.0))
                .is_ok()
                && output
                    .try_push(NoteOnEvent::new(8, addressed(8), 1.0))
                    .is_ok()
                && output
                    .try_push(NoteOffEvent::new(9, addressed(7), 0.0))
                    .is_ok()
                && output.try_push(NoteEndEvent::new(10, addressed(7))).is_ok()
                && output
                    .try_push(NoteChokeEvent::new(11, addressed(8)))
                    .is_ok()
        }
        // A tiny, positive structured attack still rounds to zero
        // in the neutral u32 field and must not become a release.
        60 => output
            .try_push(NoteOnEvent::new(7, target, 0.25 / f64::from(u32::MAX)))
            .is_ok(),
        _ => false,
    }
}

// Record the wire kind and the post-event voice mask independently of
// the echoed report. The normal synth cannot distinguish a silent attack.
fn native_probe(
    events: &mut Events<'_>,
    active: &mut u8,
    receipt: &mut [f32],
) -> Result<(), PluginError> {
    use clack_common::events::spaces::CoreEventSpace;

    let bad = PluginError::Message("unexpected native probe input");
    let failed = |_| PluginError::Message("probe output refused");
    if receipt.len() < 2 {
        return Err(bad);
    }
    receipt.fill(0.0);
    for (i, event) in events.input.iter().enumerate() {
        if event.header().time() != 7 || 2 * i + 1 >= receipt.len() {
            return Err(bad);
        }
        let (kind, bit, attack): (u8, u8, bool) = match event.as_core_event() {
            Some(CoreEventSpace::Midi(note)) if note.port_index() == 0 => match note.data() {
                [0x90, 60, 127] => (1, 1, true),
                [0x90, 60, 0] => (2, 1, false),
                [0x80, 60, 0] => (3, 1, false),
                _ => return Err(bad),
            },
            Some(CoreEventSpace::NoteOn(_) | CoreEventSpace::NoteOff(_)) => {
                let (raw, on) = match event.as_core_event() {
                    Some(CoreEventSpace::NoteOn(note)) => (note.as_raw(), true),
                    Some(CoreEventSpace::NoteOff(note)) => (note.as_raw(), false),
                    _ => return Err(bad),
                };
                if (raw.port_index, raw.channel, raw.key) != (0, 0, 60) {
                    return Err(bad);
                }
                let bit = match raw.note_id {
                    -1 if on => 1,
                    // All probe voices share port, channel and key.
                    -1 => u8::MAX,
                    7 => 2,
                    8 => 4,
                    _ => return Err(bad),
                };
                let kind = match (on, raw.velocity.to_bits()) {
                    (true, 0) => 4,
                    (true, value) if value == 1.0_f64.to_bits() => 5,
                    (false, 0) => 6,
                    _ => return Err(bad),
                };
                (kind, bit, on)
            }
            _ => return Err(bad),
        };
        if attack {
            *active |= bit;
        } else {
            *active &= !bit;
        }
        events.output.try_push(event).map_err(failed)?;
        receipt[2 * i] = f32::from(kind);
        receipt[2 * i + 1] = f32::from(*active);
    }
    if events.input.is_empty() {
        rejected_reports(events.output, *active == 1).map_err(failed)?;
        receipt[0] = 7.0;
        receipt[1] = f32::from(*active);
    }
    Ok(())
}

fn rejected_reports(
    output: &mut OutputEvents<'_>,
    unidentified: bool,
) -> Result<(), clack_common::events::io::TryPushError> {
    use clack_common::events::event_types::{
        NoteChokeEvent, NoteEndEvent, NoteOffEvent, NoteOnEvent,
    };
    use clack_common::events::{Match, Pckn};

    let id = Match::Specific(7);
    let target = Pckn::new(
        Match::Specific(0),
        Match::Specific(0),
        Match::Specific(60),
        if unidentified { Match::All } else { id },
    );
    let mixed = Pckn {
        note_id: if unidentified { id } else { Match::All },
        ..target
    };
    output.try_push(NoteEndEvent::new(7, target))?;
    output.try_push(NoteChokeEvent::new(7, target))?;
    output.try_push(NoteOnEvent::new(7, mixed, 0.0))?;
    output.try_push(NoteOffEvent::new(7, mixed, 0.0))?;
    output.try_push(NoteOnEvent::new(
        7,
        Pckn {
            port_index: Match::All,
            ..target
        },
        1.0,
    ))?;
    output.try_push(NoteOnEvent::new(7, target, f64::NAN))
}

impl PluginNotePortsImpl for TestInstrumentMainThread<'_> {
    fn count(&self, is_input: bool) -> u32 {
        u32::from(
            is_input
                || self.shared.probe_midi2
                || self.shared.probe_report_order
                || self.shared.note_probe.is_some(),
        )
    }
    fn get(&self, index: u32, is_input: bool, writer: &mut NotePortInfoWriter) {
        if index != 0
            || (!is_input
                && !self.shared.probe_midi2
                && !self.shared.probe_report_order
                && self.shared.note_probe.is_none())
        {
            return;
        }
        writer.set(&NotePortInfo {
            id: ClapId::new(0),
            name: b"Notes",
            supported_dialects: if self.shared.note_probe
                == Some(NoteProbe::MidiOnly { input: is_input })
            {
                NoteDialects::MIDI
            } else if self.shared.probe_midi2 || self.shared.probe_report_order {
                NoteDialects::CLAP | NoteDialects::MIDI | NoteDialects::MIDI2
            } else {
                NoteDialects::CLAP | NoteDialects::MIDI
            },
            preferred_dialect: Some(NoteDialect::Midi),
        });
    }
}

// ---------------------------------------------------------------------------
// Params extension
// ---------------------------------------------------------------------------

impl PluginMainThreadParams for TestInstrumentMainThread<'_> {
    fn count(&self) -> u32 {
        1
    }

    fn get_info(&self, param_index: u32, info: &mut ParamInfoWriter) {
        if param_index != 0 {
            return;
        }
        info.set(&clack_extensions::params::ParamInfo {
            id: ClapId::new(GAIN_PARAM.id.0),
            flags: ParamInfoFlags::IS_AUTOMATABLE | ParamInfoFlags::REQUIRES_PROCESS,
            cookie: Cookie::empty(),
            name: GAIN_PARAM.name.as_bytes(),
            module: b"",
            min_value: GAIN_PARAM.min_value,
            max_value: GAIN_PARAM.max_value,
            default_value: GAIN_PARAM.default_value,
        });
    }

    fn get_value(&self, param_id: ClapId) -> Option<f64> {
        (param_id.get() == GAIN_PARAM.id.0).then(|| self.shared.gain_mirror.load())
    }

    fn value_to_text(
        &self,
        param_id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> core::fmt::Result {
        if param_id.get() != GAIN_PARAM.id.0 {
            return Err(core::fmt::Error);
        }
        write!(writer, "{value:.4}x")
    }

    fn text_to_value(&self, param_id: ClapId, text: &CStr) -> Option<f64> {
        if param_id.get() != GAIN_PARAM.id.0 {
            return None;
        }
        let text = text.to_str().ok()?.trim().trim_end_matches('x').trim();
        let value: f64 = text.parse().ok()?;
        value
            .is_finite()
            .then(|| value.clamp(GAIN_PARAM.min_value, GAIN_PARAM.max_value))
    }

    fn flush(&self, input_parameter_changes: &InputEvents, _output: &mut OutputEvents) {
        for unknown in input_parameter_changes
            .iter()
            .take(block::MAX_EVENTS_PER_BLOCK)
        {
            if let Some(event) = block::translate_param_event(unknown, &GAIN_PARAM)
                && let EventKind::ParamValue(param_event) = event.kind()
            {
                self.shared
                    .gain_mirror
                    .store(GAIN_PARAM.denormalize(param_event.value));
            }
        }
    }
}

impl PluginAudioProcessorParams for TestInstrumentAudioProcessor<'_> {
    fn flush(&mut self, input_parameter_changes: &InputEvents, _output: &mut OutputEvents) {
        for unknown in input_parameter_changes
            .iter()
            .take(block::MAX_EVENTS_PER_BLOCK)
        {
            if let Some(event) = block::translate_param_event(unknown, &GAIN_PARAM)
                && let EventKind::ParamValue(param_event) = event.kind()
            {
                self.shared
                    .gain_mirror
                    .store(GAIN_PARAM.denormalize(param_event.value));
            }
        }
        self.processor
            .set_gain_plain(self.shared.gain_mirror.load());
    }
}

// ---------------------------------------------------------------------------
// Audio processor
// ---------------------------------------------------------------------------

impl<'a> TestInstrumentAudioProcessor<'a> {
    /// The body of [`PluginAudioProcessor::activate`], minus the host
    /// handles — the same mapping `test_gain` documents.
    ///
    /// **RT contract:** non-RT only — allocates per-block scratch.
    ///
    /// # Errors
    ///
    /// As [`PluginAudioProcessor::activate`]: config or preparation
    /// failure reports `ActivateFailed`; a lifecycle rejection is a
    /// host protocol violation.
    fn activate_inner(
        shared: &'a TestInstrumentShared,
        audio_config: &PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        let fail = |message| -> PluginError {
            let _ = shared.lifecycle.transition(LifecycleEvent::ActivateFailed);
            PluginError::Message(message)
        };
        let config = block::to_process_config(audio_config)
            .map_err(|_| fail("unsupported audio configuration"))?;
        let mut processor = TestInstrumentCore::new();
        let mut context = ProcessContext::new();
        processor
            .prepare(&config, &mut context)
            .map_err(|_| fail("processor preparation failed"))?;
        shared
            .lifecycle
            .transition(LifecycleEvent::Activate)
            .map_err(|_| PluginError::Message("activate outside Initialized state"))?;
        shared.gain_mirror.store(GAIN_PARAM.default_value);
        Ok(Self {
            shared,
            processor,
            context,
            config,
            scratch: BlockScratch::new(block::MAX_CHANNELS, block::MAX_EVENTS_PER_BLOCK),
            active_notes: 0,
        })
    }
}

impl<'a> PluginAudioProcessor<'a, TestInstrumentShared, TestInstrumentMainThread<'a>>
    for TestInstrumentAudioProcessor<'a>
{
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &TestInstrumentMainThread<'a>,
        shared: &'a TestInstrumentShared,
        audio_config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Self::activate_inner(shared, &audio_config)
    }

    fn process(
        &mut self,
        process: Process,
        mut audio: Audio,
        mut events: Events,
    ) -> Result<ClapProcessStatus, PluginError> {
        // Lifecycle gate — the per-block self-loop; `Process` is
        // illegal outside `Processing`.
        self.shared
            .lifecycle
            .transition(LifecycleEvent::Process)
            .map_err(|_| PluginError::Message("process outside processing state"))?;

        let frames_count = audio.frames_count();
        if frames_count > self.config.max_frames() {
            return Err(PluginError::Message(
                "frames_count exceeds negotiated maximum",
            ));
        }

        if self.shared.probe_midi2 {
            probe_midi2(&mut events);
        }
        if self.shared.probe_report_order {
            probe_report_order(&mut events);
        }
        if self.shared.note_probe == Some(NoteProbe::Legacy) {
            probe_note_dialect(&mut events);
        }
        let mut views = match audio.port_pair(0) {
            Some(mut pair) => {
                block::build_block_views(&mut pair, &mut self.scratch, self.config.max_frames())?
            }
            None => BlockViews::empty(),
        };
        let mut output_list: [&mut [f32]; block::MAX_CHANNELS] = [&mut [], &mut []];
        let (input_view, mut output_view) = block::planar_views(&mut views, &mut output_list)?;
        if self.shared.note_probe == Some(NoteProbe::Native) {
            let receipt = output_view
                .channel_mut(0)
                .ok_or(PluginError::Message("missing receipt channel"))?;
            native_probe(&mut events, &mut self.active_notes, receipt)?;
            return Ok(ClapProcessStatus::Continue);
        }

        // Mirror sync-in, then sample-accurate event application, then
        // sync-out — the same three-atomic-ops law `test_gain` uses.
        self.processor
            .set_gain_plain(self.shared.gain_mirror.load());
        let event_list =
            block::translate_events(events.input, &mut self.scratch, frames_count, |unknown| {
                block::translate_instrument_event(unknown, &GAIN_PARAM)
            })?;
        let transport = block::transport_info(process.transport, self.config.sample_rate().get());
        let inputs = [input_view];
        let mut outputs = [output_view];
        let result = self.processor.process(
            &inputs,
            &mut outputs,
            event_list,
            transport,
            &mut self.context,
        );
        self.shared.gain_mirror.store(self.processor.gain_plain());
        block::map_process_status(result)
    }

    fn deactivate(self, _main_thread: &TestInstrumentMainThread<'a>) {
        let _ = self.shared.lifecycle.transition(LifecycleEvent::Deactivate);
    }

    fn reset(&mut self) {
        self.processor
            .set_gain_plain(self.shared.gain_mirror.load());
    }

    fn start_processing(&mut self) -> Result<(), PluginError> {
        self.shared
            .lifecycle
            .transition(LifecycleEvent::StartProcessing)
            .map_err(|_| PluginError::Message("start_processing outside Activated state"))?;
        Ok(())
    }

    fn stop_processing(&mut self) {
        let _ = self
            .shared
            .lifecycle
            .transition(LifecycleEvent::StopProcessing);
    }
}
