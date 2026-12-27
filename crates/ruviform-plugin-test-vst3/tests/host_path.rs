//! Production host-path verification (Issue #630 first slice).
//!
//! These tests `dlopen` **this crate's own built cdylib** through
//! `ruviform_plugin_vst3::host::Vst3Library` — the same L0
//! in-process production host bridge the plugin host uses — and drive
//! the real VST3 ABI end to end: `GetPluginFactory` → class scan →
//! `createInstance` (component + distributed controller) →
//! initialize/activate/setupProcessing → `process` → deactivate /
//! terminate on drop. No `Plugin` port fake is involved anywhere in
//! the path — the module binary is the only artifact under test.
//!
//! The fixture binary resolves through Cargo's final-artifact location in
//! `target/<profile>/`; a missing binary is an assertion failure, never a
//! silent skip.

use std::path::PathBuf;

use ruviform_audio_core::{
    AudioFormat, ChannelLayout, PlanarBufferView, PlanarBufferViewMut, SampleFormat, SampleRate,
};
use ruviform_audio_plugin_bridge::{AttachConfig, AttachError, attach};
use ruviform_media_core::{
    DeliveryPolicy, MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey, ScheduleBudget, TimeBase,
};
use ruviform_plugin_core::{
    BusDescriptor, BusDirection, BusRole, ErasedPlugin, Event, EventKind, EventList,
    GuiFocusTarget, GuiPopupKind, HostError, HostInput, HostOutput, ParamEvent, ParamId,
    ParamValue, ParentLease, PluginFactory, ProcessConfig, ProcessContext, ProcessResult,
    resolve_workspace_fixture_artifact,
};
use ruviform_plugin_host::{
    BusReport, EndpointBounds, HostCommand, HostReply, InProcessHost, PluginHandle, PluginHost,
};
use ruviform_plugin_vst3::host::Vst3Library;

const FRAMES: usize = 64;
const FRAMES_U32: u32 = 64;

/// This crate's cdylib file name — `{DLL_PREFIX}ruviform_plugin_test_vst3{DLL_SUFFIX}`.
fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_test_vst3{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// The test spec's fixture resolution.
fn fixture_path() -> PathBuf {
    resolve_workspace_fixture_artifact(None, &fixture_lib_name())
        .expect("test fixture cdylib resolution succeeds")
}

fn load_library() -> Vst3Library {
    let path = fixture_path();
    Vst3Library::load(&path).expect("fixture dlopen succeeds")
}

/// The full legal handshake through the production host bridge:
/// `Vst3Library::load` → `factories()` → `create()` → `init` →
/// `prepare` → `start_processing` — the same sequence the L1 runner
/// drives (`prepared_plugin()` precedent in the adapter's host tests).
/// `index` selects the suite plugin (`0` = `test_gain`,
/// `1` = `test_fault`, `2` = `test_editor`, `3` = `test_stateful`,
/// `4` = `test_instrument`, `5` = `test_spawn_fail`,
/// `6` = `test_stateful_single`, `7` = `test_dynamic_params`).
fn prepared_plugin_at(index: usize) -> Box<dyn ErasedPlugin> {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 8, "the module ships eight plugins");
    let mut plugin = factories[index].create();
    plugin.init().expect("init");
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
    plugin
        .prepare(&config, &mut ProcessContext::new())
        .expect("prepare");
    plugin.start_processing().expect("start_processing");
    plugin
}

/// `test_gain`'s prepared instance — the gain oracle's entry point.
fn prepared_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(0)
}

/// `test_fault`'s prepared instance — the fault oracle's entry point.
fn prepared_fault_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(1)
}

/// `test_editor`'s prepared instance — the editor oracle's entry
/// point (its `IPlugView` is exercised through `open_gui` below and
/// the in-crate COM-level tests).
fn prepared_editor_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(2)
}

/// `test_stateful`'s prepared instance — the state oracle's entry
/// point (its `setState`/`getState` verbs are exercised through
/// `save_state`/`restore_state` below).
fn prepared_stateful_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(3)
}

/// `test_instrument`'s prepared instance — the instrument oracle's
/// entry point (its `IEventList` MIDI and `ProcessContext` transport
/// are exercised through `process_host` below).
fn prepared_instrument_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(4)
}

/// `test_stateful_single`'s prepared instance — the
/// single-component oracle's entry point. `init` is where the
/// bridge's `single_component` arm runs: own-CID detection → the
/// shared object's `cast::<IEditController>` → one `initialize` →
/// `setComponentHandler` on the shared object → no `IConnectionPoint`
/// pairing (the single arm's guard skips the pairing block; even a
/// bridge that tried would silently skip on the `None` cast).
fn prepared_single_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(6)
}

/// Drives one 64-frame stereo block of golden PCM through the
/// production path — deterministic input `0.5 / -0.25` — and returns
/// the neutral `ProcessResult` plus the output channels.
fn drive_block(plugin: &mut dyn ErasedPlugin, events: &[Event]) -> (ProcessResult, [Vec<f32>; 2]) {
    let in_left = vec![0.5_f32; FRAMES];
    let in_right = vec![-0.25_f32; FRAMES];
    let in_channels = [&in_left[..], &in_right[..]];
    let in_view = PlanarBufferView::new(&in_channels).unwrap();
    let mut out_left = vec![0.0_f32; FRAMES];
    let mut out_right = vec![0.0_f32; FRAMES];
    let result = {
        let mut out_channels = [&mut out_left[..], &mut out_right[..]];
        let mut out_view = PlanarBufferViewMut::new(&mut out_channels).unwrap();
        let inputs = [HostInput(&in_view)];
        let mut outputs = [HostOutput(&mut out_view)];
        let list = EventList::new(events, FRAMES_U32).unwrap();
        plugin.process_host(
            &inputs,
            &mut outputs,
            list,
            None,
            &mut ProcessContext::new(),
        )
    };
    (result, [out_left, out_right])
}

/// `test_gain`'s expected neutral bus table — the ABI projection
/// keeps input before output, both stereo Main. ABI bus names are
/// dynamic while `BusDescriptor::name` is `'static`, so v1 honestly
/// projects every name as the empty string (the adapter rustdoc's
/// documented limitation).
const EXPECTED_GAIN_BUSES: [BusDescriptor; 2] = [
    BusDescriptor {
        direction: BusDirection::Input,
        layout: ChannelLayout::Stereo,
        name: "",
        role: BusRole::Main,
        enabled: true,
    },
    BusDescriptor {
        direction: BusDirection::Output,
        layout: ChannelLayout::Stereo,
        name: "",
        role: BusRole::Main,
        enabled: true,
    },
];

/// The consumer-declared stereo input/output table used by the
/// attach regression test. Names are consumer-side graph metadata;
/// the cross-check intentionally compares direction, role and layout.
fn consumer_buses() -> Vec<BusDescriptor> {
    vec![
        BusDescriptor {
            direction: BusDirection::Input,
            layout: ChannelLayout::Stereo,
            name: "In",
            role: BusRole::Main,
            enabled: true,
        },
        BusDescriptor {
            direction: BusDirection::Output,
            layout: ChannelLayout::Stereo,
            name: "Out",
            role: BusRole::Main,
            enabled: true,
        },
    ]
}

fn scan_reply(descriptors: HostReply) -> Vec<ruviform_plugin_core::PluginDescriptor> {
    match descriptors {
        HostReply::Scanned(descriptors) => descriptors,
        _ => panic!("Scan returns Scanned"),
    }
}

fn instantiate_reply(reply: &HostReply) -> PluginHandle {
    match reply {
        HostReply::Instantiated { handle } => *handle,
        _ => panic!("Instantiate returns Instantiated"),
    }
}

/// Register/Scan/Instantiate/Initialize `test_gain` through the
/// production host bridge and the neutral in-process host — the
/// rf#630 reproduction path, without replacing the real fixture by a
/// mock plugin.
fn initialized_gain_inprocess_host() -> (InProcessHost, PluginHandle) {
    let library = load_library();
    let factories = library.factories();
    let mut host = InProcessHost::new();
    for factory in factories {
        host.register_factory(Box::new(factory));
    }
    let descriptors = scan_reply(host.execute(HostCommand::Scan).unwrap());
    let gain_id = descriptors
        .iter()
        .find(|descriptor| descriptor.name == "test_gain")
        .expect("the fixture ships test_gain")
        .id
        .to_owned();
    let handle = instantiate_reply(
        &host
            .execute(HostCommand::Instantiate { plugin_id: gain_id })
            .unwrap(),
    );
    host.execute(HostCommand::Initialize { handle }).unwrap();
    (host, handle)
}

/// The same real production registration/instantiate path through the
/// composite `PluginHost`, then advanced to `Processing` so
/// `attach()` can reach endpoint preparation.
fn processing_gain_plugin_host() -> (PluginHost, PluginHandle, ProcessConfig) {
    let library = load_library();
    let factories = library.factories();
    let mut host = PluginHost::new();
    for factory in factories {
        host.register_factory(Box::new(factory));
    }
    let descriptors = scan_reply(host.execute(HostCommand::Scan).unwrap());
    let gain_id = descriptors
        .iter()
        .find(|descriptor| descriptor.name == "test_gain")
        .expect("the fixture ships test_gain")
        .id
        .to_owned();
    let handle = instantiate_reply(
        &host
            .execute(HostCommand::Instantiate { plugin_id: gain_id })
            .unwrap(),
    );
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
    host.execute(HostCommand::Activate { handle, config })
        .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    (host, handle, config)
}

#[test]
fn gain_can_reactivate_on_the_same_instance() {
    let (mut host, handle, config) = processing_gain_plugin_host();
    assert!(matches!(
        host.execute(HostCommand::Deactivate { handle }),
        Err(HostError::Lifecycle(_))
    ));
    for command in [
        HostCommand::StopProcessing { handle },
        HostCommand::Deactivate { handle },
        HostCommand::Activate { handle, config },
        HostCommand::StartProcessing { handle },
    ] {
        assert_eq!(host.execute(command), Ok(HostReply::Ok));
    }
}

/// rf#630 reproduction: the real `test_gain` fixture's stereo Main
/// input/output ABI declaration reaches neutral enumeration as a
/// `Reported` table, not the pre-fix empty default that looked like
/// "declared none".
#[test]
fn reports_gain_bus_table_through_inprocess_host() {
    let (mut host, handle) = initialized_gain_inprocess_host();
    assert_eq!(
        host.buses(handle).unwrap(),
        BusReport::Reported(EXPECTED_GAIN_BUSES.to_vec())
    );
}

/// rf#1012 regression: with the fixture's real bus table projected,
/// consumer-declared stereo input/output passes bridge bus validation
/// and reaches endpoint preparation. The current in-process real ABI
/// adapters expose no `create_sendable` endpoint capability, so
/// `EndpointUnavailable` is the defined later-stage rejection today;
/// success is accepted for the future endpoint-capable implementation.
/// The rejected shape this test protects is
/// `AttachError::Bus(BusError::MissingPort)`.
#[test]
fn attach_gain_bus_validation_reaches_endpoint_preparation() {
    let (mut host, handle, config) = processing_gain_plugin_host();
    let attach_config = AttachConfig {
        buses: consumer_buses(),
        port_format: AudioFormat {
            sample_rate: SampleRate::new(48_000).unwrap(),
            layout: ChannelLayout::Stereo,
            sample_format: SampleFormat::F32,
        },
        bounds: EndpointBounds {
            max_frames: FRAMES_U32,
            channels: 2,
        },
        process_config: config,
        frame_base: TimeBase::sample_rate(48_000).unwrap(),
        policy: DeliveryPolicy::Exact,
        budget: ScheduleBudget::default(),
        input: None,
    };
    let result = attach(&mut host, handle, &attach_config);
    if let Err(AttachError::Bus(error)) = &result {
        panic!("bus validation must pass the real stereo table, got {error}");
    }
    match result {
        Ok(_) | Err(AttachError::Host(HostError::EndpointUnavailable)) => {}
        Err(error) => panic!("attach must reach endpoint preparation, got {error}"),
    }
}

/// Discovery through the production path: `Vst3Library::load` scans
/// the real binary's factory, finds the `test_gain`, `test_fault`,
/// `test_editor`, `test_stateful`, `test_instrument`,
/// `test_spawn_fail`, `test_stateful_single`, and `test_dynamic_params` component classes
/// (the distributed controller classes are filtered out, as
/// with every VST3 module), and reports each fixture's
/// vendor/name/features.
#[test]
fn discovers_suite_plugins_through_production_host() {
    let library = load_library();
    let descriptors = library.descriptors();
    assert_eq!(
        descriptors.len(),
        8,
        "only the audio component classes are plugin descriptors"
    );
    let gain = descriptors[0];
    assert_eq!(gain.name, "test_gain");
    assert_eq!(gain.vendor, "Ruviform Test");
    assert_eq!(gain.version, "0.0.0");
    assert!(gain.features.contains(&"Fx"));
    let fault = descriptors[1];
    assert_eq!(fault.name, "test_fault");
    assert_eq!(fault.vendor, "Ruviform Test");
    assert_eq!(fault.version, "0.0.0");
    assert!(fault.features.contains(&"Fx"));
    let editor = descriptors[2];
    assert_eq!(editor.name, "test_editor");
    assert_eq!(editor.vendor, "Ruviform Test");
    assert_eq!(editor.version, "0.0.0");
    assert!(editor.features.contains(&"Fx"));
    let stateful = descriptors[3];
    assert_eq!(stateful.name, "test_stateful");
    assert_eq!(stateful.vendor, "Ruviform Test");
    assert_eq!(stateful.version, "0.0.0");
    assert!(stateful.features.contains(&"Fx"));
    let instrument = descriptors[4];
    assert_eq!(instrument.name, "test_instrument");
    assert_eq!(instrument.vendor, "Ruviform Test");
    assert_eq!(instrument.version, "0.0.0");
    assert!(instrument.features.contains(&"Instrument"));
    assert!(instrument.features.contains(&"Fx"));
    let spawn_fail = descriptors[5];
    assert_eq!(spawn_fail.name, "test_spawn_fail");
    assert_eq!(spawn_fail.vendor, "Ruviform Test");
    assert_eq!(spawn_fail.version, "0.0.0");
    assert!(spawn_fail.features.contains(&"Fx"));
    let single = descriptors[6];
    assert_eq!(single.name, "test_stateful_single");
    assert_eq!(single.vendor, "Ruviform Test");
    assert_eq!(single.version, "0.0.0");
    assert!(single.features.contains(&"Fx"));
    let dynamic = descriptors[7];
    assert_eq!(dynamic.name, "test_dynamic_params");
    assert_eq!(dynamic.vendor, "Ruviform Test");
    assert_eq!(dynamic.version, "0.0.0");
    assert!(dynamic.features.contains(&"Fx"));
}

/// Actual class scan and state bytes from the two different ABI topologies.
#[test]
fn native_descriptor_id_matches_real_preset_component_classes() {
    use ruviform_plugin_vst3::preset::{
        PresetClassId, PresetError, PresetLayout, decode_v1, encode_v1,
    };

    let library = load_library();
    let descriptors = library.descriptors();
    let factories = library.factories();
    // Independent canonical display-order bytes of the actual fixture
    // component classes, from their declared UID words, not from the
    // adapter's native TUID encoding or the conversion under test.
    let distributed = PresetClassId([
        0x8d, 0x2f, 0x6b, 0x94, 0xa1, 0xc5, 0x3e, 0x07, 0xf4, 0xb8, 0x9d, 0x26, 0xc7, 0xe3, 0x5a,
        0x81,
    ]);
    let single = PresetClassId([
        0x7a, 0x3e, 0x5c, 0x91, 0x2d, 0x4f, 0x8b, 0x36, 0xe9, 0xa1, 0x6c, 0x42, 0xb5, 0xd8, 0x3f,
        0x07,
    ]);
    for (index, name, layout, expected, wrong, header) in [
        (
            3,
            "test_stateful",
            PresetLayout::Distributed,
            distributed,
            single,
            b"8D2F6B94A1C53E07F4B89D26C7E35A81",
        ),
        (
            6,
            "test_stateful_single",
            PresetLayout::Single,
            single,
            distributed,
            b"7A3E5C912D4F8B36E9A16C42B5D83F07",
        ),
    ] {
        let descriptor = descriptors[index];
        assert_eq!(descriptor.name, name);
        let class = PresetClassId::from_native_descriptor_id(descriptor.id).unwrap();
        assert_eq!(class, expected);
        let mut plugin = factories[index].create();
        plugin.init().unwrap();
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
        plugin.prepare(&config, &mut ProcessContext::new()).unwrap();
        let state = plugin.save_state().unwrap();
        assert_ne!(state, [] as [u8; 0]);
        let file = encode_v1(&state, class, layout).unwrap();
        assert_eq!(&file[8..40], header);
        assert_eq!(decode_v1(&file, expected, layout).unwrap(), state);
        assert_eq!(
            decode_v1(&file, wrong, layout),
            Err(PresetError::ClassMismatch)
        );
    }
}

/// Parameter surface through the production path: the host instantiates
/// the distributed controller via `getControllerClassId`, reads
/// `IParameterInfo`, and maps the normalized domain through
/// `normalizedParamToPlain` — the reported plain range `[0.0, 2.0]`
/// default `1.0` proves the non-identity mapping end to end.
#[test]
fn reports_gain_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 8);
    let plugin = factories[0].create();
    let params = plugin.params();
    assert_eq!(
        params.len(),
        2,
        "test_gain exposes writable gain plus the read-only capability"
    );
    let gain = params[0];
    assert_eq!(gain.id.0, 0);
    assert_eq!(gain.name, "Gain");
    assert_eq!(gain.min_value, 0.0);
    assert_eq!(gain.max_value, 2.0);
    assert_eq!(gain.default_value, 1.0);
    let readonly = params[1];
    assert_eq!(readonly.id.0, 1);
    assert_eq!(readonly.name, "ReadOnlyMeter");
    assert_eq!(readonly.min_value, 0.0);
    assert_eq!(readonly.max_value, 1.0);
    assert_eq!(readonly.default_value, 1.0);
}

/// The fault parameter surface through the production path:
/// `test_fault`'s distributed controller declares the stepped `Fault`
/// parameter — plain range `[0.0, 9.0]`, default `0.0` (`none`).
#[test]
fn reports_fault_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 8);
    let plugin = factories[1].create();
    let params = plugin.params();
    assert_eq!(params.len(), 1, "test_fault exposes exactly one parameter");
    let fault = params[0];
    assert_eq!(fault.id.0, 0);
    assert_eq!(fault.name, "Fault");
    assert_eq!(fault.min_value, 0.0);
    assert_eq!(fault.max_value, 9.0);
    assert_eq!(fault.default_value, 0.0);
}

/// The core oracle: fixed PCM golden vectors plus a normalized
/// `0.75` automation point (→ plain `1.5`) at frame offset 8 of a
/// 64-frame block. Frames 0–7 keep unity gain; frames 8–63 use `1.5`.
/// A second event-free block proves the gain persists through the
/// real ABI. Drop runs the host's deactivate/terminate teardown —
/// the uninstantiate half of the contract.
#[test]
fn processes_audio_with_sample_accurate_gain_events() {
    let mut plugin = prepared_plugin();

    // normalized 0.75 → plain 1.5, effective at frame 8.
    let events = [Event::new(
        8,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.75).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));

    let mut expected_left = vec![0.5_f32; 8];
    expected_left.extend(vec![0.75_f32; FRAMES - 8]);
    let mut expected_right = vec![-0.25_f32; 8];
    expected_right.extend(vec![-0.375_f32; FRAMES - 8]);
    assert_eq!(
        left, expected_left,
        "left channel: unity then ×1.5 at frame 8"
    );
    assert_eq!(
        right, expected_right,
        "right channel: unity then ×1.5 at frame 8"
    );

    // No new events: the adopted gain persists into the next block —
    // the whole block runs at ×1.5 through the real ABI.
    let (_result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert_eq!(left, vec![0.75_f32; FRAMES]);
    assert_eq!(right, vec![-0.375_f32; FRAMES]);
}

/// `test_fault` unarmed: an event-free block is pure pass-through —
/// `out == in` bitwise through the real ABI — and an explicit `none`
/// arming event (normalized `0.0` → plain `0.0`) stays inert.
/// (`abort`/`exit`/`hang` are never
/// driven in-process — they would kill this test binary; they are
/// L1-only faults.)
#[test]
fn fault_unarmed_and_none_mode_are_pass_through() {
    let mut plugin = prepared_fault_plugin();

    let (result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);

    // normalized 0.0 → plain 0.0 → mode `none` — still inert.
    let none_events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.0).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &none_events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// `test_fault` permission mode through the real ABI: plain trigger
/// `(8.0, 9.0]` arms a non-RT state permission refusal. The host maps
/// both save and restore to typed `PermissionDenied`; malformed state
/// while unarmed stays ordinary `PluginFailed`, and disarming restores
/// the normal state roundtrip.
#[test]
fn fault_permission_mode_is_typed_permission_denied() {
    let mut plugin = prepared_fault_plugin();
    let initial = plugin.save_state().expect("unarmed save_state");

    // Unarmed full-state oracle before the permission trigger: arm
    // the safe `error` mode (plain 4.0), prove the blob changes,
    // restore the initial bytes, and prove the next save is
    // byte-identical. This is the fault fixture's save → restore →
    // save contract, independent of the permission path below.
    let error = [fault_arm(4.0 / 9.0)];
    let (_result, _out) = drive_block(&mut *plugin, &error);
    let mutated = plugin.save_state().expect("mutated save_state");
    assert_ne!(mutated, initial);
    plugin
        .restore_state(&initial)
        .expect("unarmed restore_state");
    assert_eq!(plugin.save_state(), Ok(initial.clone()));

    // Normalized 8.5/9 → plain 8.5: inside the documented
    // `(8.0, 9.0]` permission trigger while exact plain 8.0 remains
    // the pre-existing `invalid` mode.
    let permission = [fault_arm(8.5 / 9.0)];
    let (result, _out) = drive_block(&mut *plugin, &permission);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(plugin.save_state(), Err(HostError::PermissionDenied));
    assert_eq!(
        plugin.restore_state(&initial),
        Err(HostError::PermissionDenied)
    );

    // Disarm through the RT parameter path; the instance is not
    // terminal-failed and the unarmed state contract works again.
    let none = [fault_arm(0.0)];
    let (_result, _out) = drive_block(&mut *plugin, &none);
    assert_eq!(plugin.save_state(), Ok(initial.clone()));
    assert_eq!(
        plugin.restore_state(&[0xAA, 0xBB]),
        Err(HostError::PluginFailed)
    );
}

/// `test_fault` `error` mode through the real ABI: normalized `0.5`
/// → plain `4.5` → the plugin returns `kResultFalse`, which the
/// production bridge reports as `ProcessStatus::Error` — a defined
/// rejection, not a crash. The instance stays alive: a follow-up
/// `none` event (normalized `0.0`) restores pass-through.
#[test]
fn fault_error_mode_is_defined_rejection_not_crash() {
    let mut plugin = prepared_fault_plugin();

    let error_events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.5).unwrap(),
        }),
    )];
    let (result, _out) = drive_block(&mut *plugin, &error_events);
    assert_eq!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Error,
        "armed error mode must surface as a defined process error"
    );

    // Disarm: normalized 0.0 → plain 0.0 → mode `none`.
    let none_events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.0).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &none_events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// One `Fault` arming event at normalized `normalized` — the shared
/// builder for the safe in-process fault modes below.
fn fault_arm(normalized: f64) -> Event {
    Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(normalized).unwrap(),
        }),
    )
}

/// `test_fault` `rt_alloc` mode through the real ABI: normalized
/// `0.625` → plain `5.625` → the armed block's `process()` runs a
/// bounded heap allocation and writes `f32::from(0xC8)` = `200.0` —
/// read *from* the allocated buffer — into `output[0][0]`. The
/// marker is the fixture's own report that the RT violation ran (a
/// host-side allocator cannot observe the plugin's heap); the rest
/// of the block stays pass-through. Disarm restores clean audio.
#[test]
fn fault_rt_alloc_mode_marks_armed_block() {
    let mut plugin = prepared_fault_plugin();

    let (result, [left, right]) = drive_block(&mut *plugin, &[fault_arm(0.625)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left[0], 200.0, "the heap marker proves the alloc ran");
    assert_eq!(left[1..], vec![0.5_f32; FRAMES - 1]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);

    let (result, [left, right]) = drive_block(&mut *plugin, &[fault_arm(0.0)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// `test_fault` `bad_time` mode through the real ABI: normalized
/// `0.75` → plain `6.75` → a zero-tail pass-through fixture claims
/// `TAIL_INFINITE` — `getTailSamples` reports `0xFFFFFFFF`, which
/// the production bridge surfaces as `tail_frames == u32::MAX` —
/// the bad-timing lie the host oracle detects. Disarm restores the
/// zero-tail truth.
#[test]
fn fault_bad_time_mode_claims_infinite_tail() {
    use ruviform_plugin_core::{DeclaredTail, TailFact};
    let mut plugin = prepared_fault_plugin();
    let DeclaredTail::Snapshot(initial) = plugin.declared_tail().unwrap() else {
        panic!("expected an activation-bound snapshot")
    };
    assert_eq!(initial.fact, TailFact::Zero);

    let (result, _out) = drive_block(&mut *plugin, &[fault_arm(0.75)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(
        result.tail_frames,
        u32::MAX,
        "bad_time must claim TAIL_INFINITE on getTailSamples"
    );

    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Stale));
    let (result, _out) = drive_block(&mut *plugin, &[fault_arm(0.0)]);
    assert_eq!(result.tail_frames, 0, "disarm restores a zero tail");

    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Stale));
    plugin.stop_processing().unwrap();
    plugin.deactivate().unwrap();
    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Unavailable));
    let config = ProcessConfig::new(SampleRate::new(44_100).unwrap(), 1, FRAMES_U32).unwrap();
    plugin.prepare(&config, &mut ProcessContext::new()).unwrap();
    let DeclaredTail::Snapshot(next) = plugin.declared_tail().unwrap() else {
        panic!("re-preparation must establish a new activation")
    };
    assert_eq!(next.fact, initial.fact);
    assert_ne!(next.generation, initial.generation);
    assert_eq!(next.rate_hz.get(), 44_100);
    plugin.deactivate().unwrap();
}

/// `test_fault` `invalid` mode through the real ABI: normalized
/// `0.875` → plain `7.875` → the armed block delivers a full-NaN
/// output — the invalid audio state a host must detect and isolate.
/// Disarm restores clean pass-through.
#[test]
fn fault_invalid_mode_fills_nan_outputs() {
    let mut plugin = prepared_fault_plugin();

    let (result, [left, right]) = drive_block(&mut *plugin, &[fault_arm(0.875)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert!(left.iter().all(|s| s.is_nan()));
    assert!(right.iter().all(|s| s.is_nan()));

    let (result, [left, right]) = drive_block(&mut *plugin, &[fault_arm(0.0)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// `test_editor`'s parameter surface through the production path
/// (Issue #885): its distributed controller declares the shared
/// stepped `Fault` parameter — plain range `[0.0, 9.0]`, default
/// `0.0` (`none`) — the same descriptor `test_fault` reports.
#[test]
fn editor_reports_fault_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 8);
    let plugin = factories[2].create();
    let params = plugin.params();
    assert_eq!(params.len(), 1, "test_editor exposes exactly one parameter");
    let fault = params[0];
    assert_eq!(fault.id.0, 0);
    assert_eq!(fault.name, "Fault");
    assert_eq!(fault.min_value, 0.0);
    assert_eq!(fault.max_value, 9.0);
    assert_eq!(fault.default_value, 0.0);
}

#[cfg(feature = "c3-fixture")]
#[test]
fn editor_state_survives_real_abi_change_restore_and_rejection() {
    let mut plugin = prepared_editor_plugin();
    let initial = plugin.save_state().expect("unarmed editor state");
    assert_eq!(initial.len(), 48);
    let _ = drive_block(&mut *plugin, &[fault_arm(0.5 / 9.0)]);
    let changed = plugin.save_state().expect("inert editor state");
    assert_ne!(changed, initial);
    plugin.restore_state(&initial).unwrap();
    assert_eq!(plugin.save_state(), Ok(initial.clone()));
    assert!(plugin.restore_state(&[0; 2]).is_err());
    assert_eq!(plugin.save_state(), Ok(initial));
}

/// `test_editor` audio through the production path: unarmed the
/// class is pure pass-through — `out == in` bitwise — and a
/// `ParamValue` event on a foreign parameter id (anything but the
/// `Fault` id `0`) is dropped by the component's `wanted` queue
/// filter, arming nothing and changing nothing.
#[test]
fn editor_processes_audio_as_pass_through() {
    let mut plugin = prepared_editor_plugin();
    assert_eq!(plugin.event_loss_stats().unwrap().input_skipped, 0);

    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(1),
            value: ParamValue::new(0.75).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
    assert_eq!(plugin.event_loss_stats().unwrap().input_skipped, 1);
}

/// `test_editor` `error` mode through the real ABI (Issue #885):
/// normalized `0.5` → plain `4.5` — the `Fault` event passes the
/// component's `wanted` filter, arms inside the block's `process()`,
/// and the plugin returns `kResultFalse`, which the production
/// bridge reports as `ProcessStatus::Error` — a defined rejection,
/// not a crash. The instance stays alive: a follow-up `none` event
/// (normalized `0.0`) restores pass-through.
#[test]
fn editor_fault_error_mode_is_defined_rejection() {
    let mut plugin = prepared_editor_plugin();

    let error_events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.5).unwrap(),
        }),
    )];
    let (result, _out) = drive_block(&mut *plugin, &error_events);
    assert_eq!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Error,
        "armed error mode must surface as a defined process error"
    );

    // Disarm: normalized 0.0 → plain 0.0 → mode `none`.
    let none_events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.0).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &none_events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// `open_gui` on `test_editor` through the production host bridge
/// with an opaque lease payload (`ParentLease::new(0, 0)` — payload
/// `0` is not a real HWND): on Windows the call chain reaches
/// `attached`, whose `IsWindow` gate rejects the non-window parent
/// with `kResultFalse` → `PluginFailed` (with the `setFrame(null)`
/// rollback); on non-Windows `EDITOR_PLATFORM_TYPE` is `None` →
/// `Unsupported` before `createView` is even reached. Both are
/// defined rejections — a **real** HWND attach is the #631
/// real-dock lane's evidence, not claimed here.
#[test]
fn editor_open_gui_rejects_opaque_parent_lease() {
    let mut plugin = prepared_editor_plugin();
    let Err(err) = plugin.open_gui(ParentLease::new(0, 0)) else {
        panic!("an opaque lease payload must not produce a GUI handle");
    };
    #[cfg(target_os = "windows")]
    assert_eq!(err, HostError::PluginFailed);
    #[cfg(not(target_os = "windows"))]
    assert_eq!(err, HostError::Unsupported);
}

/// `test_gain`/`test_fault` ship no editor: `createView` returns
/// null on every platform, so `open_gui` converges to the honest
/// `Unsupported` — the `test_editor` class is the suite's only GUI
/// surface.
#[test]
fn gain_and_fault_have_no_editor_view() {
    for mut plugin in [prepared_plugin(), prepared_fault_plugin()] {
        let Err(err) = plugin.open_gui(ParentLease::new(0, 0)) else {
            panic!("test_gain/test_fault ship no editor — open_gui must fail");
        };
        assert_eq!(err, HostError::Unsupported);
    }
}

/// The seam-backed editor verbs (`set_gui_focus_target` /
/// `set_gui_popup`, Issue #630 slice 3) reach `Vst3Plugin` through
/// the production bridge: with no GUI open every arm answers the
/// defined `Unsupported` — on `test_editor` (a GUI class whose view
/// is simply not open) and on `test_gain` (a class with no view at
/// all) alike.
#[test]
fn editor_verbs_without_open_gui_are_unsupported() {
    for mut plugin in [prepared_editor_plugin(), prepared_plugin()] {
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::Editor),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 3 }),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::HostWindow),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::Dialog, true),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::ChildWindow, false),
            Err(HostError::Unsupported)
        );
    }
}

/// A declined `open_gui` rolls the view back (`PluginFailed` on
/// Windows where `IsWindow` rejects the opaque lease, `Unsupported`
/// off-Windows where the platform type is absent) — either way no
/// view is stored, so the editor verbs keep answering `Unsupported`
/// afterwards rather than reaching a stale `IPlugView`.
#[test]
fn editor_verbs_after_declined_open_stay_unsupported() {
    let mut plugin = prepared_editor_plugin();
    let _ = plugin.open_gui(ParentLease::new(0, 0));
    assert_eq!(
        plugin.set_gui_focus_target(GuiFocusTarget::Editor),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 3 }),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_popup(GuiPopupKind::Dialog, true),
        Err(HostError::Unsupported)
    );
}

/// Window-text of `hwnd` as a `String` — empty when `hwnd` is dead
/// or carries no title (`GetWindowText*` decline foreign or stale
/// handles rather than faulting the caller).
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
fn window_text(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};

    // SAFETY: `GetWindowText*` accept any HWND value; `buf` is a
    // valid writable buffer for the reported length.
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        let mut buf = vec![0u16; usize::try_from(len).unwrap_or(0) + 1];
        let read = GetWindowTextW(
            hwnd,
            buf.as_mut_ptr(),
            i32::try_from(buf.len()).unwrap_or(i32::MAX),
        );
        String::from_utf16_lossy(&buf[..usize::try_from(read).unwrap_or(0)])
    }
}

/// `EnumChildWindows` callback — records into `lparam` the first
/// HWND whose title starts with the `rvf-test-editor-child-` token.
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
unsafe extern "system" fn find_child_surface(
    hwnd: windows_sys::Win32::Foundation::HWND,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> i32 {
    if window_text(hwnd).starts_with("rvf-test-editor-child-") {
        // SAFETY: `lparam` is the caller's `&mut HWND` for the
        // callback's duration.
        unsafe { *(lparam as *mut windows_sys::Win32::Foundation::HWND) = hwnd };
        return 0;
    }
    1
}

/// `EnumWindows` callback — same shape for the top-level
/// `rvf-test-editor-popup-` dialog surface.
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
unsafe extern "system" fn find_popup_surface(
    hwnd: windows_sys::Win32::Foundation::HWND,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> i32 {
    if window_text(hwnd).starts_with("rvf-test-editor-popup-") {
        // SAFETY: `lparam` is the caller's `&mut HWND` for the
        // callback's duration.
        unsafe { *(lparam as *mut windows_sys::Win32::Foundation::HWND) = hwnd };
        return 0;
    }
    1
}

/// Windows-only real-HWND lane: `open_gui` on a real container HWND,
/// then every editor verb through the production bridge — no test
/// fake anywhere in the path. Oracles: the fixture stamps verb
/// tokens into the editor child HWND's title
/// (`rvf-test-editor-attach-{n}|{ev},{ev},…`), `GetFocus` witnesses
/// the real focus moves (`Editor` → editor child, `HostWindow` →
/// container), `EnumChildWindows` finds the `WS_CHILD` popup
/// surface under the editor child and `EnumWindows` the `WS_POPUP`
/// dialog surface by title.
#[cfg(target_os = "windows")]
#[ignore = "requires a Windows window station — real HWND verification lane"]
#[expect(unsafe_code)]
#[test]
fn editor_verbs_drive_real_windows_through_bridge() {
    use std::ptr;

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, EnumChildWindows, EnumWindows, GW_CHILD, GetWindow,
        IsWindow, WS_OVERLAPPED,
    };

    let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: valid class name, nulls where Win32 permits; the
    // returned HWND is this thread's — every subsequent call drives
    // it on the same thread.
    let parent = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            ptr::null(),
            WS_OVERLAPPED,
            0,
            0,
            320,
            240,
            ptr::null_mut(),
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    assert!(!parent.is_null(), "cannot create a container HWND");

    let mut plugin = prepared_editor_plugin();
    plugin
        .open_gui(ParentLease::new(0, parent as u64))
        .expect("open_gui on a real parent HWND");

    // SAFETY: `parent` is a live HWND this thread owns; the editor
    // child lives under it.
    unsafe {
        let editor_child: HWND = GetWindow(parent, GW_CHILD);
        assert!(
            !editor_child.is_null(),
            "attached must create the editor child"
        );

        // `Editor` — `onFocus(1)`: the fixture SetFocus's the child.
        plugin
            .set_gui_focus_target(GuiFocusTarget::Editor)
            .expect("focus target Editor");
        assert_eq!(GetFocus(), editor_child, "f:1 must move real focus");

        // `EditorElement` — the seam's `apply_focus` delivery token.
        plugin
            .set_gui_focus_target(GuiFocusTarget::EditorElement { element: 7 })
            .expect("focus target EditorElement");

        // `ChildWindow` — a real `WS_CHILD` surface under the
        // editor child.
        plugin
            .set_gui_popup(GuiPopupKind::ChildWindow, true)
            .expect("popup ChildWindow open");
        let mut child_surface: HWND = ptr::null_mut();
        let _ = EnumChildWindows(
            editor_child,
            Some(find_child_surface),
            &raw mut child_surface as LPARAM,
        );
        assert!(
            !child_surface.is_null(),
            "EnumChildWindows must find rvf-test-editor-child-1"
        );

        // `Dialog` — the real `WS_POPUP` surface (top-level — found
        // by its unique title through `EnumWindows`).
        plugin
            .set_gui_popup(GuiPopupKind::Dialog, true)
            .expect("popup Dialog open");
        let mut popup_surface: HWND = ptr::null_mut();
        let _ = EnumWindows(Some(find_popup_surface), &raw mut popup_surface as LPARAM);
        assert!(
            !popup_surface.is_null(),
            "EnumWindows must find rvf-test-editor-popup-1"
        );

        // `HostWindow` — real SetFocus back to the container, and the
        // plugin gets its `onFocus(false)` notification (`f:0`).
        plugin
            .set_gui_focus_target(GuiFocusTarget::HostWindow)
            .expect("focus target HostWindow");
        assert_eq!(GetFocus(), parent, "focus must return to the container");

        // The whole verb chain rides the title-token channel.
        let title = window_text(editor_child);
        for token in ["f:1", "fe:7:1", "co:1", "po:1", "f:0"] {
            assert!(title.contains(token), "missing {token} in {title}");
        }

        // Close both surfaces, then `close_gui` tears everything down.
        plugin
            .set_gui_popup(GuiPopupKind::ChildWindow, false)
            .expect("popup ChildWindow close");
        plugin
            .set_gui_popup(GuiPopupKind::Dialog, false)
            .expect("popup Dialog close");
        plugin.close_gui().expect("close_gui");
        assert_eq!(IsWindow(editor_child), 0, "removed must destroy the child");

        let _ = DestroyWindow(parent);
    }
}

/// `test_stateful`'s parameter surface through the production path:
/// the same `Gain` parameter `test_gain` declares — plain `[0.0, 2.0]`,
/// default `1.0`, automatable — read back through the distributed
/// controller's `IParameterInfo`.
#[test]
fn stateful_reports_gain_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 8);
    let plugin = factories[3].create();
    let params = plugin.params();
    assert_eq!(
        params.len(),
        1,
        "test_stateful exposes exactly one parameter"
    );
    let gain = params[0];
    assert_eq!(gain.id.0, 0);
    assert_eq!(gain.name, "Gain");
    assert_eq!(gain.min_value, 0.0);
    assert_eq!(gain.max_value, 2.0);
    assert_eq!(gain.default_value, 1.0);
}

/// `test_stateful`'s audio law through the production path — the
/// `test_gain` DSP verbatim: a normalized `0.75` event (→ plain
/// `1.5`) at offset 8 switches frames 8–63, and the gain persists
/// into the next block.
#[test]
fn stateful_processes_audio_with_sample_accurate_gain_events() {
    let mut plugin = prepared_stateful_plugin();

    let events = [Event::new(
        8,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.75).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));

    let mut expected_left = vec![0.5_f32; 8];
    expected_left.extend(vec![0.75_f32; FRAMES - 8]);
    let mut expected_right = vec![-0.25_f32; 8];
    expected_right.extend(vec![-0.375_f32; FRAMES - 8]);
    assert_eq!(left, expected_left);
    assert_eq!(right, expected_right);

    let (_result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert_eq!(left, vec![0.75_f32; FRAMES]);
    assert_eq!(right, vec![-0.375_f32; FRAMES]);
}

/// The state oracle through the production VST3 bridge: `save_state`
/// drives `IComponent::getState` + `IEditController::getState` and
/// frames the two payloads; `restore_state` drives the documented
/// `component.setState` → `component.getState` →
/// `controller.setComponentState` → `controller.setState` sequence.
/// The save → mutate → restore → save round-trip is byte-exact —
/// the determinism the L1 e2e asserts out-of-process.
#[test]
fn stateful_save_mutate_restore_save_round_trips() {
    use ruviform_plugin_core::DeclaredTail;
    let mut plugin = prepared_stateful_plugin();

    // Initial save — default plain gain 1.0 / normalized 0.5.
    // Framed blob: [u32 comp_len][comp][u32 ctrl_len][ctrl], each
    // payload the fixture's 20-byte v2 `["RFST"][ver=2][f64][cksum]`
    // blob.
    let initial = plugin.save_state().expect("save_state");
    assert_eq!(initial.len(), 48, "two 20-byte payloads + two u32 lengths");
    assert_eq!(&initial[0..4], &20_u32.to_le_bytes());
    assert_eq!(&initial[4..8], b"RFST");
    assert_eq!(
        f64::from_le_bytes(initial[12..20].try_into().unwrap()),
        1.0,
        "component payload: plain gain"
    );
    assert_eq!(&initial[24..28], &20_u32.to_le_bytes());
    assert_eq!(&initial[28..32], b"RFST");
    assert_eq!(
        f64::from_le_bytes(initial[36..44].try_into().unwrap()),
        0.5,
        "controller payload: normalized value"
    );

    // Deterministic: an immediate second save is byte-identical.
    let again = plugin.save_state().expect("save_state");
    assert_eq!(again, initial);

    // Mutate through the real ABI: normalized 0.375 → plain 0.75 at
    // offset 0 — the whole block runs at ×0.75 and the cell adopts it.
    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.375).unwrap(),
        }),
    )];
    let (_result, [left, _right]) = drive_block(&mut *plugin, &events);
    assert_eq!(left, vec![0.375_f32; FRAMES]);

    // The mutated save differs — the component payload carries the
    // new plain gain (the controller payload keeps its last-set
    // normalized value: param events reach the component, not the
    // controller mirror).
    let mutated = plugin.save_state().expect("save_state");
    assert_ne!(mutated, initial);
    assert_eq!(
        f64::from_le_bytes(mutated[12..20].try_into().unwrap()),
        0.75
    );

    // Restore the initial blob — the documented verb sequence runs
    // and the re-saved blob is byte-identical to the initial save.
    assert!(matches!(
        plugin.declared_tail(),
        Ok(DeclaredTail::Snapshot(_))
    ));
    plugin.restore_state(&initial).expect("restore_state");
    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Stale));
    let restored = plugin.save_state().expect("save_state");
    assert_eq!(restored, initial, "save → restore → save is exact");

    // Audio proves the restored gain drives the DSP again: ×1.0 —
    // `out == in` through the real ABI.
    let (_result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// A malformed state blob is a defined `PluginFailed`, never a
/// silent accept — and the instance survives: `save_state` still
/// works afterwards (fault isolation through the real verbs).
#[test]
fn stateful_restore_rejects_malformed_blob() {
    let mut plugin = prepared_stateful_plugin();
    plugin.save_state().expect("save_state");

    // Too short to be the framed format → foreign passthrough → the
    // component payload fails the codec → `PluginFailed`.
    assert_eq!(
        plugin.restore_state(&[0xAA, 0xBB]),
        Err(HostError::PluginFailed)
    );
    // A well-framed blob with a corrupted component magic →
    // `PluginFailed` at `component.setState`.
    let mut corrupt = plugin.save_state().expect("save_state");
    corrupt[4] ^= 0xFF;
    assert_eq!(plugin.restore_state(&corrupt), Err(HostError::PluginFailed));
    // A well-framed blob with one trailing byte → the adapter's
    // `unframe_state` requires `ctrl_end == blob.len()` →
    // `PluginFailed` before any plugin verb runs.
    let mut trailing = plugin.save_state().expect("save_state");
    trailing.push(0x00);
    assert_eq!(
        plugin.restore_state(&trailing),
        Err(HostError::PluginFailed)
    );
    // A well-framed blob whose component payload carries a NaN
    // gain → the stale checksum fails integrity before the value
    // check → `kResultFalse` → `PluginFailed` at `component.setState`.
    let mut nan = plugin.save_state().expect("save_state");
    nan[12..20].copy_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(plugin.restore_state(&nan), Err(HostError::PluginFailed));
    // A checksum-corrupt component payload → `PluginFailed`.
    let mut corrupt_sum = plugin.save_state().expect("save_state");
    corrupt_sum[20] ^= 0xFF;
    assert_eq!(
        plugin.restore_state(&corrupt_sum),
        Err(HostError::PluginFailed)
    );
    // A version this build does not know → `PluginFailed`.
    let mut future = plugin.save_state().expect("save_state");
    future[8..12].copy_from_slice(&3_u32.to_le_bytes());
    assert_eq!(plugin.restore_state(&future), Err(HostError::PluginFailed));
    // The instance is still alive and its state surface intact.
    plugin.save_state().expect("save_state still works");
}

/// Restore accepts a framed blob whose payloads are the legacy
/// 16-byte v1 layout and the next `save_state` re-serializes the
/// current v2 layout — migration observable through the production
/// bridge (the frame shrinks in, grows out). A valid-core extension
/// tail on the component payload degrades the same way.
#[test]
fn stateful_restore_migrates_v1_and_degrades_extension() {
    let mut plugin = prepared_stateful_plugin();
    let canonical = plugin.save_state().expect("save_state");

    // Craft a v1 frame: [u32 16][v1 comp][u32 16][v1 ctrl] — each
    // payload is the v2 core with the version field rewritten to 1.
    let comp_v1: Vec<u8> = canonical[4..20]
        .iter()
        .enumerate()
        .map(|(i, &b)| if i == 4 { 1 } else { b })
        .collect();
    let ctrl_v1: Vec<u8> = canonical[28..44]
        .iter()
        .enumerate()
        .map(|(i, &b)| if i == 4 { 1 } else { b })
        .collect();
    let mut v1_frame = Vec::new();
    v1_frame.extend_from_slice(&16_u32.to_le_bytes());
    v1_frame.extend_from_slice(&comp_v1);
    v1_frame.extend_from_slice(&16_u32.to_le_bytes());
    v1_frame.extend_from_slice(&ctrl_v1);

    plugin.restore_state(&v1_frame).expect("v1 restores");
    // The re-save re-serializes canonical v2 — migrated state grew
    // the checksum field back.
    let migrated = plugin.save_state().expect("save_state");
    assert_eq!(migrated, canonical, "v1 in → canonical v2 out");

    // A v2 component payload + unknown extension tail: comp_len 24,
    // valid checksum over the 16-byte core → degraded accept; the
    // re-save drops the tail.
    let mut degraded = Vec::new();
    degraded.extend_from_slice(&24_u32.to_le_bytes());
    degraded.extend_from_slice(&canonical[4..24]);
    degraded.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    degraded.extend_from_slice(&canonical[24..]);
    plugin.restore_state(&degraded).expect("degraded restores");
    let resaved = plugin.save_state().expect("save_state");
    assert_eq!(resaved, canonical, "degraded in → canonical v2 out");
}

/// `test_stateful_single`'s parameter surface through the production
/// path: the class reports its *own* CID from `getControllerClassId`,
/// so the bridge's `single_component` arm resolves `IEditController`
/// by casting the component — and the parameter scan proves the
/// shared object answers the controller surface (`Gain`, plain
/// `[0.0, 2.0]`, default `1.0`).
#[test]
fn single_component_reports_gain_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 8);
    let plugin = factories[6].create();
    let params = plugin.params();
    assert_eq!(
        params.len(),
        1,
        "test_stateful_single exposes exactly one parameter"
    );
    let gain = params[0];
    assert_eq!(gain.id.0, 0);
    assert_eq!(gain.name, "Gain");
    assert_eq!(gain.min_value, 0.0);
    assert_eq!(gain.max_value, 2.0);
    assert_eq!(gain.default_value, 1.0);
}

/// The single-component state oracle through the production VST3
/// bridge — the arm this class exists to reach. `single_component
/// == true` → `save_state` runs `component.getState` only and frames
/// `[u32 comp_len][comp][u32 0]` — 24 bytes total, `ctrl_len = 0`:
/// the empty-controller-payload shape only a real single-component
/// binary produces (the distributed classes always frame two
/// payloads). The save → mutate → restore → save round-trip is
/// byte-exact and the restored gain drives the DSP — all on the one
/// shared object, one `initialize`/`terminate` pair (the fixture's
/// strict contracts would fail `init`/teardown on a double call).
#[test]
fn single_component_save_mutate_restore_save_round_trips() {
    let mut plugin = prepared_single_plugin();

    // Initial save — default plain gain 1.0. Single-component
    // framing: [u32 comp_len][comp payload][u32 ctrl_len = 0] —
    // 4 + 20 + 4 = 28 bytes, the `ctrl_len = 0` arm.
    let initial = plugin.save_state().expect("save_state");
    assert_eq!(
        initial.len(),
        28,
        "one 20-byte component payload + two u32 lengths (ctrl_len = 0)"
    );
    assert_eq!(&initial[0..4], &20_u32.to_le_bytes());
    assert_eq!(&initial[4..8], b"RFST");
    assert_eq!(
        f64::from_le_bytes(initial[12..20].try_into().unwrap()),
        1.0,
        "component payload: plain gain"
    );
    assert_eq!(
        &initial[24..28],
        &0_u32.to_le_bytes(),
        "single-component save frames an empty controller payload"
    );

    // Deterministic: an immediate second save is byte-identical.
    let again = plugin.save_state().expect("save_state");
    assert_eq!(again, initial);

    // Mutate through the real ABI: normalized 0.375 → plain 0.75 at
    // offset 0 — the whole block runs at ×0.75 and the shared cell
    // adopts it.
    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.375).unwrap(),
        }),
    )];
    let (_result, [left, _right]) = drive_block(&mut *plugin, &events);
    assert_eq!(left, vec![0.375_f32; FRAMES]);

    // The mutated save differs — same 28-byte single-component
    // frame, new plain gain in the component payload.
    let mutated = plugin.save_state().expect("save_state");
    assert_eq!(mutated.len(), 28);
    assert_eq!(
        f64::from_le_bytes(mutated[12..20].try_into().unwrap()),
        0.75
    );
    assert_eq!(&mutated[24..28], &0_u32.to_le_bytes());

    // Restore the initial blob — the single-component restore arm
    // (`component.setState` → `component.getState`, no controller
    // state verbs) runs and the re-saved blob is byte-identical to
    // the initial save.
    plugin.restore_state(&initial).expect("restore_state");
    let restored = plugin.save_state().expect("save_state");
    assert_eq!(restored, initial, "save → restore → save is exact");

    // Audio proves the restored gain drives the DSP again: ×1.0 —
    // `out == in` through the real ABI on the shared object.
    let (_result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// A malformed state blob on the single-component class is a
/// defined `PluginFailed`, never a silent accept — same contract as
/// the distributed class, same fault isolation: the instance
/// survives and `save_state` still works afterwards.
#[test]
fn single_component_restore_rejects_malformed_blob() {
    let mut plugin = prepared_single_plugin();
    plugin.save_state().expect("save_state");

    // Too short to be the framed format → foreign passthrough → the
    // component payload fails the codec → `PluginFailed`.
    assert_eq!(
        plugin.restore_state(&[0xAA, 0xBB]),
        Err(HostError::PluginFailed)
    );
    // A well-framed blob with a corrupted component magic →
    // `PluginFailed` at `component.setState`.
    let mut corrupt = plugin.save_state().expect("save_state");
    corrupt[4] ^= 0xFF;
    assert_eq!(plugin.restore_state(&corrupt), Err(HostError::PluginFailed));
    // A well-framed blob with one trailing byte → `unframe_state`
    // requires `ctrl_end == blob.len()` → `PluginFailed` before any
    // plugin verb runs.
    let mut trailing = plugin.save_state().expect("save_state");
    trailing.push(0x00);
    assert_eq!(
        plugin.restore_state(&trailing),
        Err(HostError::PluginFailed)
    );
    // A well-framed blob whose component payload carries a NaN
    // gain → the stale checksum fails integrity before the value
    // check → `kResultFalse` → `PluginFailed` at `component.setState`.
    let mut nan = plugin.save_state().expect("save_state");
    nan[12..20].copy_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(plugin.restore_state(&nan), Err(HostError::PluginFailed));
    // The instance is still alive and its state surface intact.
    plugin.save_state().expect("save_state still works");
}

/// The stateless classes keep the honest `Unsupported` on both state
/// verbs — `test_fault` now carries its own state surface, leaving
/// `test_stateful`/`test_stateful_single` as the gain-state fixtures.
#[test]
fn stateless_classes_decline_state_verbs() {
    for mut plugin in [
        prepared_plugin(),
        #[cfg(not(feature = "c3-fixture"))]
        prepared_editor_plugin(),
        prepared_instrument_plugin(),
    ] {
        assert_eq!(plugin.save_state(), Err(HostError::Unsupported));
        assert_eq!(
            plugin.restore_state(&[0xAA, 0xBB]),
            Err(HostError::Unsupported)
        );
    }
}

fn midi(offset: u32, kind: MidiKind) -> Event {
    Event::new(
        offset,
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind,
        }),
    )
}

fn note_on(offset: u32) -> Event {
    midi(
        offset,
        MidiKind::NoteOn {
            key: NoteKey::new(69).unwrap(),
            velocity: u32::MAX,
        },
    )
}

fn note_off(offset: u32) -> Event {
    midi(
        offset,
        MidiKind::NoteOff {
            key: NoteKey::new(69).unwrap(),
            velocity: 0,
        },
    )
}

/// `test_instrument` note lifecycle through the production host
/// bridge in-process: a retriggered note-on makes every block's
/// frame 0 the triangle's `-1` extreme; switching to note-off lets
/// the fixed 2400-frame release decay to exact silence — the
/// neutral→VST3 `IEventList`→fixture event path end to end, no L1
/// pipeline.
#[test]
fn instrument_note_lifecycle_releases_to_silence() {
    let mut plugin = prepared_instrument_plugin();

    // Sounding phase: note-on retriggered at offset 0 every block.
    let on = [note_on(0)];
    for _ in 0..4 {
        let (_result, [left, _right]) = drive_block(&mut *plugin, &on);
        assert_eq!(left[0].to_bits(), (-1.0_f32).to_bits());
    }

    // Release phase: ONE note-off, then empty blocks — the fixture
    // law restarts the 2400-frame release on every NoteOff, so a
    // repeated note-off would hold the voice in release forever.
    // 2400 frames ≈ 38 blocks of 64 — drive 48 and require the tail
    // silent.
    let off = [note_off(0)];
    let empty: [Event; 0] = [];
    for block in 0..48 {
        let events: &[Event] = if block == 0 { &off } else { &empty };
        let (_result, [left, right]) = drive_block(&mut *plugin, events);
        if block >= 44 {
            assert!(
                left.iter().all(|&s| s == 0.0) && right.iter().all(|&s| s == 0.0),
                "block {block}: release tail must be exact silence"
            );
        }
    }
}

/// The existing #1332 raw ABI probe attests the exact two attacks and two
/// releases. The MIDI1 running-status release must use the same typed VST3
/// `NoteOff` as an explicit release. PCM alone cannot distinguish them because
/// the fixture's neutral note renderer also accepts MIDI1 zero-velocity `On`.
#[test]
fn real_vst3_legacy_zero_release_l0() {
    const FLAG: &str = "RUVIFORM_RF1332_PROBE";
    if std::env::var_os(FLAG).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "real_vst3_legacy_zero_release_l0", "--nocapture"])
            .env(FLAG, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let key = NoteKey::new(60).unwrap();
    let attack = midi(
        4,
        MidiKind::NoteOn {
            key,
            velocity: u32::MAX,
        },
    );
    let explicit = midi(6, MidiKind::NoteOff { key, velocity: 0 });
    let legacy = midi(6, MidiKind::NoteOn { key, velocity: 0 });
    let mut plugin = prepared_instrument_plugin();
    let _ = drive_block(&mut *plugin, &[attack, attack, explicit, legacy]);
    let mut reports = Vec::new();
    plugin.drain_output_reports(&mut reports);
    let ack = midi(
        19,
        MidiKind::NoteOn {
            key: NoteKey::new(62).unwrap(),
            velocity: u32::MAX,
        },
    );
    assert_eq!(
        reports,
        [ack],
        "legacy zero release did not reach typed VST3 NoteOff"
    );
    println!("raw VST3 ABI acknowledged both releases");
}

use std::sync::Arc;

use ruviform_audio_plugin_bridge::{
    DispatchStage, ParamBinding, ParamDispatchLedger, ParamTargetTable, TargetId, TargetResolution,
};
use ruviform_graph::{GraphBuilder, NodeDef, NodeKind};
use ruviform_media_core::{MediaTime, PlanGeneration, TransportPlanBuilder};
use ruviform_plugin_core::{
    ParamFlags, ParamInfo, ParamWriteMeans, ParamWriteRejection, check_param_write_for,
};

/// rf#1089 — the production-enumerated surface oracle: exactly two
/// parameters, writable `Gain` at id 0, read-only `ReadOnlyMeter` at
/// id 1 with the fixed capability shape.
fn assert_gain_readonly_surface(params: &[ParamInfo]) {
    assert_eq!(
        params.len(),
        2,
        "test_gain exposes writable gain plus the read-only capability"
    );
    let gain = params[0];
    assert_eq!(gain.id, ParamId(0));
    assert!(gain.flags.contains(ParamFlags::AUTOMATABLE));
    assert!(!gain.flags.contains(ParamFlags::READONLY));
    let readonly = params[1];
    assert_eq!(readonly.id, ParamId(1));
    assert_eq!(readonly.name, "ReadOnlyMeter");
    assert!(readonly.flags.contains(ParamFlags::READONLY));
    assert!(!readonly.flags.contains(ParamFlags::AUTOMATABLE));
    assert_eq!(readonly.min_value, 0.0);
    assert_eq!(readonly.max_value, 1.0);
    assert_eq!(readonly.default_value, 1.0);
}

/// rf#1089 — the typed-reject matrix on the real enumerated
/// `ParamInfo` (never a mock table): `TimedEvent`/`BlockBoundary`
/// reject `ReadOnly`, `Immediate` rejects `UnsupportedMeans` (the
/// means is the more fundamental rejection), the writable gain
/// accepts.
fn assert_readonly_write_matrix(params: &[ParamInfo]) {
    for means in [ParamWriteMeans::TimedEvent, ParamWriteMeans::BlockBoundary] {
        assert_eq!(
            check_param_write_for(params, ParamId(1), means),
            Err(ParamWriteRejection::ReadOnly),
            "{means:?} on the read-only parameter must typed-reject"
        );
    }
    assert_eq!(
        check_param_write_for(params, ParamId(1), ParamWriteMeans::Immediate),
        Err(ParamWriteRejection::UnsupportedMeans),
    );
    assert_eq!(
        check_param_write_for(params, ParamId(0), ParamWriteMeans::TimedEvent),
        Ok(()),
        "the writable positive control must pass the gate"
    );
}

/// rf#1089 — the binding/plan/ledger oracle's outcome, retained for
/// the post-write invariance assertions.
struct WriteOracle {
    table: ParamTargetTable,
    gain_target: TargetId,
    readonly_target: TargetId,
    gain_binding: ParamBinding,
    readonly_binding: ParamBinding,
}

/// Builds the target table over the real enumeration, runs the write
/// gate (the rejected read-only write never enters the transport
/// plan; the accepted writable write does), and asserts the ledger
/// negative matrix: exactly one entry on the writable target, no
/// observation for the read-only target — the rejection was not
/// misdelivered to another target.
fn build_write_oracle(params: &[ParamInfo]) -> WriteOracle {
    let mut graph = GraphBuilder::new();
    let (node, _) = graph.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: Vec::new(),
    });
    let mut table = ParamTargetTable::new();
    let gain_target = TargetId(1);
    let readonly_target = TargetId(2);
    let gain_binding = table.bind(gain_target, node, ParamId(0), params).unwrap();
    let readonly_binding = table
        .bind(readonly_target, node, ParamId(1), params)
        .unwrap();

    let base = TimeBase::sample_rate(48_000).unwrap();
    let mut plan_builder = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1));
    let TargetResolution::Resolved(readonly_now) = table.resolve(readonly_target) else {
        panic!("readonly target is bound");
    };
    assert_eq!(
        check_param_write_for(params, readonly_now.param, ParamWriteMeans::TimedEvent),
        Err(ParamWriteRejection::ReadOnly),
    );
    // Rejected — no `plan_builder.event(...)` call for this target.
    let TargetResolution::Resolved(gain_now) = table.resolve(gain_target) else {
        panic!("gain target is bound");
    };
    plan_builder
        .event(
            MediaTime::new(8, base),
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: gain_now.param,
                value: ParamValue::new(0.75).unwrap(),
            }),
        )
        .unwrap();
    let plan = Arc::new(plan_builder.build());

    let mut ledger = ParamDispatchLedger::new();
    assert_eq!(ledger.record_plan(&plan, &table, node), 1);
    assert!(
        ledger.query(readonly_target).is_none(),
        "the rejected read-only write must not reach the dispatch ledger"
    );
    let observation = ledger
        .query(gain_target)
        .expect("the accepted writable write is ledgered");
    assert!(matches!(observation.stage, DispatchStage::Scheduled));
    WriteOracle {
        table,
        gain_target,
        readonly_target,
        gain_binding,
        readonly_binding,
    }
}

/// rf#1089 — read-only value-invariance oracle: even a rogue direct
/// process event for the read-only id (a consumer bypassing the typed
/// gate) is never consumed by the fixture — the output keeps
/// following the gain law alone. Were the rogue write misdelivered to
/// the gain target, the output would jump to silence (normalized 0.0
/// → plain 0.0); bit-exact persistence of the ×1.5 output proves the
/// negative isolation.
fn assert_rogue_readonly_event_inert(plugin: &mut dyn ErasedPlugin, readonly_id: ParamId) {
    let rogue = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: readonly_id,
            value: ParamValue::new(0.0).unwrap(),
        }),
    )];
    let (_result, [left, right]) = drive_block(plugin, &rogue);
    assert_eq!(
        left,
        vec![0.75_f32; FRAMES],
        "the rogue read-only event must not perturb the gain law"
    );
    assert_eq!(right, vec![-0.375_f32; FRAMES]);
}

/// rf#1089 — writable positive control through the real ABI process
/// path: normalized 0.75 → plain 1.5 at frame 8.
fn assert_writable_positive_control(plugin: &mut dyn ErasedPlugin) {
    let events = [Event::new(
        8,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.75).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(plugin, &events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    let mut expected_left = vec![0.5_f32; 8];
    expected_left.extend(vec![0.75_f32; FRAMES - 8]);
    let mut expected_right = vec![-0.25_f32; 8];
    expected_right.extend(vec![-0.375_f32; FRAMES - 8]);
    assert_eq!(left, expected_left, "writable positive control, left");
    assert_eq!(right, expected_right, "writable positive control, right");
}

/// rf#1089 — post-write invariance: binding generations did not
/// advance, the pinned resolutions still hold, and the descriptor /
/// parameter enumeration is bit-identical.
fn assert_identity_invariant(
    plugin: &mut dyn ErasedPlugin,
    oracle: &WriteOracle,
    descriptor_before: &ruviform_plugin_core::PluginDescriptor,
    params_before: &[ParamInfo],
) {
    assert_eq!(
        oracle
            .table
            .resolve_pin(oracle.gain_target, oracle.gain_binding.generation),
        Some(oracle.gain_binding),
        "the gain binding generation must not advance on a rejected write"
    );
    assert_eq!(
        oracle
            .table
            .resolve_pin(oracle.readonly_target, oracle.readonly_binding.generation),
        Some(oracle.readonly_binding),
    );
    assert_eq!(&plugin.descriptor(), descriptor_before);
    let params_after: Vec<_> = plugin.params().to_vec();
    assert_eq!(params_after.len(), params_before.len());
    for (before, after) in params_before.iter().zip(params_after.iter()) {
        assert_eq!(before.id, after.id);
        assert_eq!(before.name, after.name);
        assert_eq!(before.flags, after.flags);
        assert_eq!(before.min_value, after.min_value);
        assert_eq!(before.max_value, after.max_value);
        assert_eq!(before.default_value, after.default_value);
    }
}

/// rf#1089 — the read-only capability contract end to end through the
/// production ABI: enumeration exposes `ReadOnlyMeter`, writes to it
/// are typed-rejected before plan/dispatch, the fixture never consumes
/// even a rogue direct event for the read-only id (its value is fixed
/// at the default for the instance lifetime), the writable gain
/// positive control still flows, and neither the rejection nor the
/// rogue event disturbs target bindings, binding generations, the
/// descriptor, or a second instance.
#[test]
fn readonly_param_typed_reject_positive_control_and_isolation() {
    let mut plugin = prepared_plugin();
    let descriptor_before = plugin.descriptor();
    let params_before: Vec<_> = plugin.params().to_vec();
    assert_gain_readonly_surface(&params_before);
    assert_readonly_write_matrix(&params_before);
    let oracle = build_write_oracle(&params_before);

    assert_writable_positive_control(&mut *plugin);
    assert_rogue_readonly_event_inert(&mut *plugin, ParamId(1));

    // Instance isolation: a second instance never saw any write and
    // renders the unity-gain law.
    let mut other = prepared_plugin();
    let (_result, [other_left, other_right]) = drive_block(&mut *other, &[]);
    assert_eq!(other_left, vec![0.5_f32; FRAMES]);
    assert_eq!(other_right, vec![-0.25_f32; FRAMES]);

    assert_identity_invariant(&mut *plugin, &oracle, &descriptor_before, &params_before);
}
/// Isolate the state plane from C3.12's Windows-only display oracle.
/// Build the matching c3-fixture cdylib next to the runner first.
#[cfg(feature = "c3-fixture")]
#[test]
#[ignore = "requires separately built matching c3-fixture runner and cdylib"]
fn editor_state_round_trips_twice_over_dedicated_l1() {
    use ruviform_plugin_host::{OutOfProcessIsolation, OutOfProcessSpec};
    let library = load_library();
    let descriptor = *library
        .descriptors()
        .iter()
        .find(|d| d.name == "test_editor")
        .unwrap();
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(
        descriptor,
        env!("CARGO_BIN_EXE_ruviform-plugin-test-vst3-l1-runner").into(),
    );
    spec.isolation = OutOfProcessIsolation::Dedicated;
    host.register_out_of_process(spec).unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: descriptor.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("instance missing")
    };
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
    for cmd in [
        HostCommand::Initialize { handle },
        HostCommand::Activate { handle, config },
        HostCommand::StartProcessing { handle },
    ] {
        host.execute(cmd).unwrap();
    }
    let snapshot = |host: &mut PluginHost| {
        let HostReply::State { bytes } = host.execute(HostCommand::SaveState { handle }).unwrap()
        else {
            panic!("state missing")
        };
        bytes
    };
    let original = snapshot(&mut host);
    assert_eq!(original.len(), 48);
    let a = [0.5_f32; FRAMES];
    let inputs = [&a[..], &a[..]];
    let input = PlanarBufferView::new(&inputs).unwrap();
    for round in 1..=2 {
        let before = host.audio_counters(handle).unwrap();
        let events = [fault_arm(0.5 / 9.0)];
        let mut left = [0.0; FRAMES];
        let mut right = [0.0; FRAMES];
        let mut views = [&mut left[..], &mut right[..]];
        let mut output = PlanarBufferViewMut::new(&mut views).unwrap();
        host.process(
            handle,
            &[HostInput(&input)],
            &mut [HostOutput(&mut output)],
            EventList::new(&events, FRAMES_U32).unwrap(),
            None,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        // SaveState can exclude a queued block. Wait for the child's reply first.
        loop {
            let current = host.audio_counters(handle).unwrap();
            if current.completed_blocks > before.completed_blocks {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "round {round}: block timed out, before={before:?}, current={current:?}"
            );
            std::thread::yield_now();
        }
        let changed = snapshot(&mut host);
        let after = host.audio_counters(handle).unwrap();
        assert!(
            after.submitted_blocks == before.submitted_blocks + 1
                && after.completed_blocks == before.completed_blocks + 1
                && after.child_rejected_completions == 0
                && after.dropped_submits == 0
                && after.terminal_inflight_abandoned == 0,
            "round {round}: before={before:?}, after={after:?}"
        );
        assert_ne!(changed, original, "round {round}: {after:?}");
        host.execute(HostCommand::RestoreState {
            handle,
            bytes: original.clone(),
        })
        .unwrap();
        assert_eq!(snapshot(&mut host), original);
    }
    for cmd in [
        HostCommand::StopProcessing { handle },
        HostCommand::Deactivate { handle },
        HostCommand::Destroy { handle },
    ] {
        host.execute(cmd).unwrap();
    }
    assert_eq!(host.lifecycle_state(handle), None);
}

mod offline_control {
    use super::*;
    const DYNAMIC_INDEX: usize = 7;
    include!("../../ruviform-audio-plugin-bridge/tests/support/offline_chunk_pcm.rs");
}
