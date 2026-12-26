//! Production host-path verification (Issue #630 CLAP slice).
//!
//! These tests `dlopen` **this crate's own built cdylib** through
//! `ruviform_plugin_clap::host::ClapLibrary` — the same L0
//! in-process production host bridge the plugin host uses — and drive
//! the real CLAP ABI end to end: `clap_entry` → factory scan →
//! `clap_plugin_factory.create_plugin` → `plugin.init` →
//! `plugin.activate` → `start_processing` → `clap_process` →
//! `stop_processing`/`deactivate`/`destroy` on drop. No `Plugin` port
//! fake is involved anywhere in the path — the shared object is the
//! only artifact under test.
//!
//! The fixture binary resolves through Cargo's final-artifact location in
//! `target/<profile>/`; a missing binary is an assertion failure, never a
//! silent skip.

mod native_notes;
mod note_dialect_contract;

use std::path::PathBuf;

use ruviform_audio_core::{
    AudioFormat, ChannelLayout, PlanarBufferView, PlanarBufferViewMut, SampleFormat, SampleRate,
};
use ruviform_audio_plugin_bridge::{AttachConfig, AttachError, attach};
use ruviform_media_core::{
    DeliveryPolicy, MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey, ScheduleBudget, TimeBase,
};
use ruviform_plugin_clap::host::ClapLibrary;
use ruviform_plugin_core::{
    BusDescriptor, BusDirection, BusRole, ErasedPlugin, Event, EventKind, EventList,
    GuiFocusTarget, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPopupKind, GuiSize, HostError,
    HostInput, HostOutput, ParamEvent, ParamId, ParamValue, ParentLease, PluginFactory,
    ProcessConfig, ProcessContext, ProcessResult, resolve_workspace_fixture_artifact,
};
use ruviform_plugin_host::{
    BusReport, EndpointBounds, HostCommand, HostReply, InProcessHost, PluginHandle, PluginHost,
};

const FRAMES: usize = 64;
const FRAMES_U32: u32 = 64;

/// This crate's cdylib file name — `{DLL_PREFIX}ruviform_plugin_test_clap{DLL_SUFFIX}`.
fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_test_clap{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// The test spec's fixture resolution.
fn fixture_path() -> PathBuf {
    resolve_workspace_fixture_artifact(None, &fixture_lib_name())
        .expect("test fixture cdylib resolution succeeds")
}

fn load_library() -> ClapLibrary {
    let path = fixture_path();
    ClapLibrary::load(&path).expect("fixture dlopen succeeds")
}

fn expected_suite_size() -> usize {
    7 + usize::from(cfg!(feature = "stateful-tail-fixture"))
}

/// The full legal handshake through the production host bridge:
/// `ClapLibrary::load` → `factories()` → `create()` → `init` →
/// `prepare` → `start_processing` — the same sequence the L1 runner
/// drives (`prepared_plugin()` precedent in the adapter's host tests).
/// `index` selects the suite plugin (`0` = `test_gain`,
/// `1` = `test_fault`, `2` = `test_stateful`, `3` = `test_instrument`,
/// `4` = `test_editor`, `6` = `test_dynamic_params`).
fn prepared_plugin_at(index: usize) -> Box<dyn ErasedPlugin> {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), expected_suite_size());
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

/// `test_stateful`'s prepared instance — the state oracle's entry
/// point.
fn prepared_stateful_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(2)
}

/// `test_instrument`'s prepared instance — the instrument oracle's
/// entry point.
fn prepared_instrument_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(3)
}

/// `test_editor`'s prepared instance — the gui/pass-through oracle's
/// entry point.
fn prepared_editor_plugin() -> Box<dyn ErasedPlugin> {
    prepared_plugin_at(4)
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

/// Discovery through the production path: `ClapLibrary::load` scans
/// the real binary's `clap_entry`, finds the `test_gain`,
/// `test_fault`, `test_stateful`, `test_instrument` and
/// `test_editor` plugin descriptors, and reports each fixture's
/// vendor/name/features.
#[test]
fn discovers_suite_plugins_through_production_host() {
    let library = load_library();
    let descriptors = library.descriptors();
    assert_eq!(descriptors.len(), expected_suite_size());
    let legacy_ids: Vec<_> = descriptors[..7]
        .iter()
        .map(|descriptor| descriptor.id)
        .collect();
    assert_eq!(
        legacy_ids,
        [
            "org.ruviform-test.clap-test-gain",
            "org.ruviform-test.clap-test-fault",
            "org.ruviform-test.clap-test-stateful",
            "org.ruviform-test.clap-test-instrument",
            "org.ruviform-test.clap-test-editor",
            "org.ruviform-test.clap-test-spawn-fail",
            "org.ruviform-test.clap-test-dynamic-params",
        ]
    );
    #[cfg(feature = "stateful-tail-fixture")]
    {
        let stateful_tail = descriptors[7];
        assert_eq!(
            stateful_tail.id,
            "org.ruviform-test.clap-test-stateful-tail"
        );
        assert_eq!(stateful_tail.name, "test_stateful_tail");
    }
    let gain = descriptors[0];
    assert_eq!(gain.name, "test_gain");
    assert_eq!(gain.vendor, "Ruviform Test");
    assert_eq!(gain.version, "0.0.0");
    assert!(gain.features.contains(&"audio-effect"));
    let fault = descriptors[1];
    assert_eq!(fault.name, "test_fault");
    assert_eq!(fault.vendor, "Ruviform Test");
    assert_eq!(fault.version, "0.0.0");
    assert!(fault.features.contains(&"audio-effect"));
    let stateful = descriptors[2];
    assert_eq!(stateful.name, "test_stateful");
    assert_eq!(stateful.vendor, "Ruviform Test");
    assert_eq!(stateful.version, "0.0.0");
    assert!(stateful.features.contains(&"audio-effect"));
    let instrument = descriptors[3];
    assert_eq!(instrument.name, "test_instrument");
    assert_eq!(instrument.vendor, "Ruviform Test");
    assert_eq!(instrument.version, "0.0.0");
    assert!(instrument.features.contains(&"instrument"));
    let editor = descriptors[4];
    assert_eq!(editor.name, "test_editor");
    assert_eq!(editor.vendor, "Ruviform Test");
    assert_eq!(editor.version, "0.0.0");
    assert!(editor.features.contains(&"audio-effect"));
    let dynamic = descriptors[6];
    assert_eq!(dynamic.name, "test_dynamic_params");
    assert_eq!(dynamic.vendor, "Ruviform Test");
    assert_eq!(dynamic.version, "0.0.0");
    assert!(dynamic.features.contains(&"audio-effect"));
}

/// Parameter surface through the production path: the host
/// instantiates a throwaway plugin at load time, reads the `params`
/// extension (`clap_plugin_params.get_info`), and maps the plain
/// domain directly — the reported plain range `[0.0, 2.0]` default
/// `1.0` proves the parameter contract end to end.
#[test]
fn reports_gain_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 7);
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

/// The fault parameter surface through the production path: the
/// `params` extension reports the stepped `Fault` parameter — plain
/// range `[0.0, 9.0]`, default `0.0` (`none`).
#[test]
fn reports_fault_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 7);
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
/// 64-frame block — the host bridge denormalizes it into a CLAP
/// `ParamValueEvent` carrying plain `1.5`. Frames 0–7 keep unity
/// gain; frames 8–63 use `1.5`. A second event-free block proves the
/// gain persists through the real ABI. Drop runs the host's
/// stop/deactivate/destroy teardown — the uninstantiate half of the
/// contract.
#[test]
fn processes_audio_with_sample_accurate_gain_events() {
    let mut plugin = prepared_plugin();

    // normalized 0.75 → host denormalize → plain 1.5, effective at
    // frame 8.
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
/// (`abort`/`exit`/`hang` are never driven in-process — they would
/// kill this test binary; they are L1-only faults.)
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
/// → plain `4.5` → the plugin returns `CLAP_PROCESS_ERROR`, which
/// the production bridge reports as `ProcessStatus::Error` — a
/// defined rejection, not a crash. The instance stays alive: a
/// follow-up `none` event (normalized `0.0`) restores pass-through.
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
/// `TAIL_INFINITE` — the plugin reports `CLAP_PROCESS_TAIL`, which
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
    assert_eq!(initial.fact, TailFact::Unavailable);

    let (result, _out) = drive_block(&mut *plugin, &[fault_arm(0.75)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(
        result.tail_frames,
        u32::MAX,
        "bad_time must claim TAIL_INFINITE via CLAP_PROCESS_TAIL"
    );

    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Snapshot(initial)));
    let (result, _out) = drive_block(&mut *plugin, &[fault_arm(0.0)]);
    assert_eq!(result.tail_frames, 0, "disarm restores a zero tail");

    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Snapshot(initial)));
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

/// `test_fault` `bad_time` output event through the production host's
/// `drain_output_reports` (Issue #842): the armed block pushes a
/// `ParamValue` stamped `u32::MAX` onto `events.output`, and the
/// production bridge — no longer a `void` sink — translates it
/// faithfully into a canonical report: the malformed stamp survives
/// as `frame_offset == u32::MAX`, plain `0.0` normalizes to `0.0`.
/// An `OutputEvents::void()` sink could never produce this evidence.
#[test]
fn fault_bad_time_output_event_is_host_observable() {
    let mut plugin = prepared_fault_plugin();

    let (result, _out) = drive_block(&mut *plugin, &[fault_arm(0.75)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));

    let mut reports = Vec::new();
    plugin.drain_output_reports(&mut reports);
    assert_eq!(
        reports.len(),
        1,
        "the armed block must emit exactly the malformed output event"
    );
    assert_eq!(
        reports[0].frame_offset(),
        u32::MAX,
        "the out-of-block stamp translates faithfully as observable evidence"
    );
    let EventKind::ParamValue(param) = reports[0].kind() else {
        panic!("the output event must land as a ParamValue report");
    };
    assert_eq!(param.param_id, ParamId(0));
    assert_eq!(param.value.get(), 0.0);

    // The drain empties the pending buffer — a second drain returns
    // nothing fabricated.
    reports.clear();
    plugin.drain_output_reports(&mut reports);
    assert!(reports.is_empty(), "drained reports must not repeat");
}

/// `test_fault` `invalid` output event through the same drain: the
/// armed block pushes a `ParamValue` carrying `NaN`, which the
/// canonical `ParamValue` type cannot honestly carry — a defined
/// skip, not a fabricated `0.0`. The `bad_time` block first proves
/// the drain path is live (an empty drain after `invalid` is only
/// meaningful against a drain that demonstrably moves events).
#[test]
fn fault_invalid_output_event_is_defined_skip() {
    let mut plugin = prepared_fault_plugin();

    drive_block(&mut *plugin, &[fault_arm(0.75)]);
    let mut reports = Vec::new();
    plugin.drain_output_reports(&mut reports);
    assert_eq!(
        reports.len(),
        1,
        "the live drain must deliver bad_time's event first"
    );
    reports.clear();

    let (result, _out) = drive_block(&mut *plugin, &[fault_arm(0.875)]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    plugin.drain_output_reports(&mut reports);
    assert!(
        reports.is_empty(),
        "the NaN payload is a defined skip — nothing reaches the drain"
    );
}

/// `test_stateful`'s parameter surface through the production path:
/// the `params` extension reports the same gain contract as
/// `test_gain` — plain range `[0.0, 2.0]`, default `1.0`.
#[test]
fn reports_stateful_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 7);
    let plugin = factories[2].create();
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

/// Extracts the plain gain from the fixture's 20-byte v2 state blob —
/// `[u32 LE "RFST"][u32 LE version=2][f64 LE][u32 LE checksum]`; the
/// f64 sits at offset 8.
fn blob_gain(blob: &[u8]) -> f64 {
    assert_eq!(blob.len(), 20, "the CLAP state stream is one 20-byte blob");
    assert_eq!(&blob[0..4], b"RFST");
    assert_eq!(&blob[4..8], &2_u32.to_le_bytes());
    f64::from_le_bytes(blob[8..16].try_into().unwrap())
}

/// The `test_stateful` host-path round-trip: real `clap.ext.state`
/// `save`/`load` through the production `ClapLibrary` bridge —
/// save(initial, gain 1.0) → mutate to 0.75 via a `ParamValue` event
/// → save(mutated) → mutate to 1.75 → save → restore(initial) →
/// save == initial byte-exact → audio proves the restored gain drives
/// the DSP.
#[test]
fn stateful_save_mutate_restore_save_round_trips() {
    use ruviform_plugin_core::DeclaredTail;
    let mut plugin = prepared_stateful_plugin();

    // --- save(initial): default plain gain 1.0 ---
    let initial = plugin.save_state().expect("save_state");
    assert_eq!(blob_gain(&initial), 1.0);
    // Deterministic: an immediate second save is byte-identical.
    let again = plugin.save_state().expect("save_state");
    assert_eq!(again, initial, "save → save is byte-identical");

    // --- mutate → 0.75: normalized 0.375 → plain 0.75 @ frame 0 ---
    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.375).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &events);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.375_f32; FRAMES]);
    assert_eq!(right, vec![-0.1875_f32; FRAMES]);
    let mutated = plugin.save_state().expect("save_state");
    assert_ne!(mutated, initial, "the mutation must change the blob");
    assert_eq!(blob_gain(&mutated), 0.75);

    // --- mutate → 1.75: normalized 0.875 → plain 1.75 @ frame 0 ---
    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.875).unwrap(),
        }),
    )];
    let (_result, [left, right]) = drive_block(&mut *plugin, &events);
    assert_eq!(left, vec![0.875_f32; FRAMES]);
    assert_eq!(right, vec![-0.4375_f32; FRAMES]);
    let third = plugin.save_state().expect("save_state");
    assert_eq!(blob_gain(&third), 1.75);
    assert_ne!(third, mutated);

    // --- restore(initial) → save == initial, byte-exact ---
    assert!(matches!(
        plugin.declared_tail(),
        Ok(DeclaredTail::Snapshot(_))
    ));
    plugin.restore_state(&initial).expect("restore_state");
    assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Stale));
    let restored = plugin.save_state().expect("save_state");
    assert_eq!(
        restored, initial,
        "save → mutate → restore → save is byte-exact"
    );

    // Audio proves the restored gain drives the DSP: ×1.0 — `out`
    // equals the constant input on both channels.
    let (_result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// Malformed state blobs are defined `PluginFailed` rejections —
/// never silent accepts — and the instance survives: `save_state`
/// keeps working afterwards (the defined-rejection half of the
/// state contract, in-process).
#[test]
fn stateful_restore_rejects_malformed_blob() {
    let mut plugin = prepared_stateful_plugin();

    let valid = plugin.save_state().expect("save_state");
    assert_eq!(blob_gain(&valid), 1.0);

    // Truncated blob → `PluginFailed`.
    assert_eq!(
        plugin.restore_state(&valid[..8]),
        Err(HostError::PluginFailed)
    );
    // Corrupted magic → `PluginFailed`.
    let mut corrupt = valid.clone();
    corrupt[0] ^= 0xFF;
    assert_eq!(plugin.restore_state(&corrupt), Err(HostError::PluginFailed));
    // Checksum mismatch → `PluginFailed`.
    let mut corrupt_sum = valid.clone();
    corrupt_sum[16] ^= 0xFF;
    assert_eq!(
        plugin.restore_state(&corrupt_sum),
        Err(HostError::PluginFailed)
    );
    // A version this build does not know → `PluginFailed`.
    let mut future = valid.clone();
    future[4..8].copy_from_slice(&3_u32.to_le_bytes());
    assert_eq!(plugin.restore_state(&future), Err(HostError::PluginFailed));
    // Non-finite payload (stale checksum → fails integrity) →
    // `PluginFailed`.
    let mut nan = valid.clone();
    nan[8..16].copy_from_slice(&f64::NAN.to_bits().to_le_bytes());
    assert_eq!(plugin.restore_state(&nan), Err(HostError::PluginFailed));

    // The rejected writes left the instance alive and its state
    // surface intact — `save_state` still returns the valid blob.
    let still = plugin.save_state().expect("save_state");
    assert_eq!(still, valid, "rejected restores must not corrupt state");
}

/// Restore accepts the legacy 16-byte v1 layout and a v2 core plus
/// an unknown extension tail — the next `save_state` re-serializes
/// canonical v2 in both cases: migration and forward-compat degrade
/// through the production `clap.ext.state` bridge.
#[test]
fn stateful_restore_migrates_v1_and_degrades_extension() {
    let mut plugin = prepared_stateful_plugin();
    let canonical = plugin.save_state().expect("save_state");
    assert_eq!(blob_gain(&canonical), 1.0);

    // v1 in → v2 out: the migration path through `clap.ext.state`.
    let mut v1 = canonical[..16].to_vec();
    v1[4..8].copy_from_slice(&1_u32.to_le_bytes());
    plugin.restore_state(&v1).expect("v1 restores");
    let migrated = plugin.save_state().expect("save_state");
    assert_eq!(migrated, canonical, "v1 in → canonical v2 out");

    // v2 core + extension tail → degraded accept, tail dropped.
    let mut degraded = canonical.clone();
    degraded.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    plugin.restore_state(&degraded).expect("degraded restores");
    let resaved = plugin.save_state().expect("save_state");
    assert_eq!(resaved, canonical, "degraded in → canonical v2 out");

    // The restored gain still drives the DSP.
    let (_result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
}

/// The stateless fixtures keep their honest capability decline: no
/// `clap.ext.state` extension → `save_state`/`restore_state` report
/// `HostError::Unsupported`, never a fabricated blob.
#[test]
fn stateless_classes_decline_state_verbs() {
    let mut gain = prepared_plugin();
    assert_eq!(gain.save_state(), Err(HostError::Unsupported));
    assert_eq!(gain.restore_state(&[1, 2, 3]), Err(HostError::Unsupported));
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

/// Actual CLAP input-kind and output-report contract; the fixture's
/// normal instrument conversion would mask a typed zero-attack bug.
#[test]
fn real_clap_note_dialect_v21_l0() {
    let Some(probe) =
        note_dialect_contract::in_probe_process("real_clap_note_dialect_v21_l0", false)
    else {
        return;
    };
    let mut plugin = prepared_instrument_plugin();
    note_dialect_contract::check(&probe, |events| {
        let (result, _) = drive_block(&mut *plugin, events);
        assert_ne!(result.status, ruviform_plugin_core::ProcessStatus::Error);
        let mut reports = Vec::new();
        plugin.drain_output_reports(&mut reports);
        (reports, plugin.event_loss_stats().unwrap())
    });
}

/// `test_instrument` note lifecycle through the production host
/// bridge in-process: a retriggered note-on makes every block's
/// frame 0 the triangle's `-1` extreme; switching to note-off lets
/// the fixed 2400-frame release decay to exact silence — the
/// neutral→CLAP→fixture event path end to end, no L1 pipeline.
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

/// `test_editor`'s parameter surface through the production path
/// (Issue #630, mirroring VST3 #885): the class declares the shared
/// stepped `Fault` parameter through `clap.ext.params` — plain range
/// `[0.0, 9.0]`, default `0.0` (`none`) — the same descriptor
/// `test_fault` reports.
#[test]
fn editor_reports_fault_param_in_plain_domain() {
    let library = load_library();
    let factories = library.factories();
    assert_eq!(factories.len(), 7);
    let plugin = factories[4].create();
    let params = plugin.params();
    assert_eq!(params.len(), 1, "test_editor exposes exactly one parameter");
    let fault = params[0];
    assert_eq!(fault.id.0, 0);
    assert_eq!(fault.name, "Fault");
    assert_eq!(fault.min_value, 0.0);
    assert_eq!(fault.max_value, 9.0);
    assert_eq!(fault.default_value, 0.0);
}

/// `test_editor` audio through the production host bridge: unarmed
/// the class is pure pass-through — `out == in` bitwise — and a
/// `ParamValue` event on a foreign parameter id (anything but the
/// `Fault` id `0`) is dropped at the event-translation boundary,
/// arming nothing and changing nothing.
#[test]
fn editor_processes_audio_as_pass_through() {
    let mut plugin = prepared_editor_plugin();
    assert_eq!(plugin.event_loss_stats().unwrap().input_skipped, 0);

    let (result, [left, right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);

    // A foreign ParamValue event (param id 1 — the editor declares
    // only id 0) is inert.
    let foreign = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(1),
            value: ParamValue::new(0.5).unwrap(),
        }),
    )];
    let (result, [left, right]) = drive_block(&mut *plugin, &foreign);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
    assert_eq!(right, vec![-0.25_f32; FRAMES]);
    assert_eq!(plugin.event_loss_stats().unwrap().input_skipped, 1);
}

/// `test_editor` `error` mode through the production host bridge
/// (Issue #630, mirroring VST3 #885): normalized `0.5` → plain `4.5`
/// — the `Fault` event passes `block::translate_param_event`, arms
/// inside the block's `process()`, and the plugin reports
/// `ProcessStatus::Error` — a defined rejection, not a crash. The
/// instance stays alive: a follow-up `none` event (normalized `0.0`)
/// restores pass-through.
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
/// `clap.ext.gui` `set_parent`, whose `IsWindow` gate rejects the
/// non-window parent → the host rolls back via `destroy` →
/// `PluginFailed`; on non-Windows `EDITOR_GUI_API` is `None` →
/// `Unsupported` before `create` is even reached. Both are defined
/// rejections — a **real** HWND attach is the `scarecrow173/ruviform#631`
/// real-attach lane's evidence, not claimed here. The failed open
/// leaves the instance usable: `close_gui` honestly reports no open
/// GUI and audio still flows afterwards.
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

    // The rollback ran `destroy` — no GUI is open, so `close_gui`
    // reports the honest `Unsupported`, and the instance still
    // processes audio (defined rejection, not instance corruption).
    assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
    let (result, [left, _right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
}

/// `test_gain`/`test_fault`/`test_stateful`/`test_instrument` ship no
/// `clap.ext.gui` extension: `get_extension::<PluginGui>()` finds
/// nothing, so `open_gui` converges to the honest `Unsupported` on
/// every platform — `test_editor` is the suite's only GUI surface.
#[test]
fn non_editor_classes_decline_open_gui() {
    for mut plugin in [
        prepared_plugin(),
        prepared_fault_plugin(),
        prepared_stateful_plugin(),
        prepared_instrument_plugin(),
    ] {
        let Err(err) = plugin.open_gui(ParentLease::new(0, 0)) else {
            panic!("non-editor classes ship no gui extension — open_gui must fail");
        };
        assert_eq!(err, HostError::Unsupported);
    }
}

/// `test_editor` before any `open_gui`: the session verbs have no
/// live GUI to act on — every one converges to the defined
/// `Err(Unsupported)` through the production bridge (`host.rs`'s
/// `self.gui.is_none()` gates), on every OS. The refusal leaves the
/// instance healthy: audio still flows afterwards.
#[test]
fn editor_gui_verbs_decline_without_open_gui() {
    let mut plugin = prepared_editor_plugin();
    assert_eq!(
        plugin.set_gui_size(GuiSize {
            width: 800.0,
            height: 600.0,
        }),
        Err(HostError::Unsupported)
    );
    assert_eq!(plugin.set_gui_visibility(true), Err(HostError::Unsupported));
    assert_eq!(
        plugin.set_gui_visibility(false),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_parent(ParentLease::new(0, 0)),
        Err(HostError::Unsupported)
    );
    assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));

    let (result, [left, _right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
}

/// `test_gain`/`test_fault`/`test_stateful`/`test_instrument` ship no
/// `clap.ext.gui` extension and hold no GUI state — the same four
/// session verbs converge to the adapter/trait default
/// `Err(Unsupported)`, the same defined refusal `open_gui` already
/// reports for these classes.
#[test]
fn non_editor_classes_decline_gui_verbs() {
    for mut plugin in [
        prepared_plugin(),
        prepared_fault_plugin(),
        prepared_stateful_plugin(),
        prepared_instrument_plugin(),
    ] {
        assert_eq!(
            plugin.set_gui_size(GuiSize {
                width: 800.0,
                height: 600.0,
            }),
            Err(HostError::Unsupported)
        );
        assert_eq!(plugin.set_gui_visibility(true), Err(HostError::Unsupported));
        assert_eq!(
            plugin.set_gui_visibility(false),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_parent(ParentLease::new(0, 0)),
            Err(HostError::Unsupported)
        );
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
    }
}

/// The Issue #630 editor verbs — `send_gui_key`, `set_gui_focus`,
/// `set_gui_focus_target`, `set_gui_popup` — converge to the
/// defined `Err(Unsupported)` without an open GUI through the
/// production bridge (`host.rs`'s `editor_ops` gate), on every OS
/// (non-Windows `open_gui` itself declines, so this gate is the
/// only reachable refusal there). The refusal leaves the instance
/// healthy: audio still flows afterwards.
#[test]
fn editor_verb_surface_declines_without_open_gui() {
    let mut plugin = prepared_editor_plugin();
    let key_a = GuiKeyEvent {
        direction: GuiKeyDirection::Down,
        key: 'a',
        key_code: 0x41,
        modifiers: GuiModifiers::NONE,
    };
    assert_eq!(plugin.send_gui_key(key_a), Err(HostError::Unsupported));
    let key_up = GuiKeyEvent {
        direction: GuiKeyDirection::Up,
        ..key_a
    };
    assert_eq!(plugin.send_gui_key(key_up), Err(HostError::Unsupported));
    assert_eq!(plugin.set_gui_focus(true), Err(HostError::Unsupported));
    assert_eq!(plugin.set_gui_focus(false), Err(HostError::Unsupported));
    assert_eq!(
        plugin.set_gui_focus_target(GuiFocusTarget::Editor),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 7 }),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_focus_target(GuiFocusTarget::HostWindow),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_popup(GuiPopupKind::ChildWindow, true),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        plugin.set_gui_popup(GuiPopupKind::Dialog, false),
        Err(HostError::Unsupported)
    );

    let (result, [left, _right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
}

/// `test_gain`/`test_fault`/`test_stateful`/`test_instrument` ship
/// no `ruviform.editor-ops` extension — the Issue #630 verbs
/// converge to the same defined `Err(Unsupported)` the GUI gate
/// already reports for these classes (they cannot open a GUI, so
/// the verbs never reach the extension query anyway).
#[test]
fn non_editor_classes_decline_editor_verbs() {
    let key_a = GuiKeyEvent {
        direction: GuiKeyDirection::Down,
        key: 'a',
        key_code: 0x41,
        modifiers: GuiModifiers::NONE,
    };
    for mut plugin in [
        prepared_plugin(),
        prepared_fault_plugin(),
        prepared_stateful_plugin(),
        prepared_instrument_plugin(),
    ] {
        assert_eq!(plugin.send_gui_key(key_a), Err(HostError::Unsupported));
        assert_eq!(plugin.set_gui_focus(true), Err(HostError::Unsupported));
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::Editor),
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
    }
}

/// Windows-only real-HWND coverage of the `ruviform#754` CLAP editor
/// verb chain through the production host bridge — the CLAP
/// counterpart of the VST3 real lane. A hidden top-level parent is
/// created with `CreateWindowExW`, `open_gui` attaches the fixture's
/// real `WS_CHILD` HWND, and every verb is observed through Win32
/// directly: `GetWindow(GW_CHILD)`/`GetParent`/`IsWindow` for
/// attach/detach, `GetWindowRect` for the `set_gui_size` resize
/// (the fixture is resize-capable — `can_resize` → `true`), and
/// `GetWindowLongW(GWL_STYLE) & WS_VISIBLE` for hide/show (the
/// parent stays hidden, so `IsWindowVisible`'s ancestor-chain check
/// cannot observe the child's own visibility state). `set_gui_parent`
/// against a second parent hits the fixture's `gui already embedded`
/// rejection → `PluginFailed`. `#[ignore]` keeps it out of the
/// default lane — it needs an interactive window station; run with
/// `cargo test -p ruviform-plugin-test-clap --test host_path --
/// --ignored`. This is verb-level coverage only — real dock,
/// message pump, pixels, input/focus and re-open belong to the
/// `scarecrow173/ruviform#631` real-editor lane.
#[cfg(target_os = "windows")]
#[ignore = "requires an interactive Windows window station — real-HWND lane"]
#[expect(unsafe_code)]
#[test]
fn editor_gui_verbs_over_real_child_hwnd() {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GW_CHILD, GWL_STYLE, GetParent, GetWindow, GetWindowLongW,
        GetWindowRect, IsWindow, WS_OVERLAPPED, WS_VISIBLE,
    };

    // Hidden top-level parents (STATIC needs no class registration)
    // — they exist only to own the child; no message pump is needed.
    let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
    let make_parent = || unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_OVERLAPPED,
            0,
            0,
            320,
            240,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    let parent = make_parent();
    let parent2 = make_parent();
    assert!(
        !parent.is_null() && !parent2.is_null(),
        "cannot create parents"
    );

    let mut plugin = prepared_editor_plugin();
    // `open_gui` → is_api_supported → create → set_parent → show.
    plugin
        .open_gui(ParentLease::new(0, parent as usize as u64))
        .expect("open_gui attaches the real child HWND");

    unsafe {
        let child: HWND = GetWindow(parent, GW_CHILD);
        assert!(!child.is_null(), "open_gui must create a child HWND");
        assert_eq!(GetParent(child), parent, "child must be parented");
        assert_ne!(IsWindow(child), 0, "child must be a live window");
        // `show` ran during open_gui — the child's own WS_VISIBLE bit
        // is set (the hidden parent makes IsWindowVisible unusable).
        let style = GetWindowLongW(child, GWL_STYLE).cast_unsigned();
        assert_ne!(style & WS_VISIBLE, 0, "child starts visible");

        // `set_gui_size` → can_resize gate → set_size → SetWindowPos:
        // the child HWND must really become 800x600.
        plugin
            .set_gui_size(GuiSize {
                width: 800.0,
                height: 600.0,
            })
            .expect("resize-capable fixture accepts set_gui_size");
        let mut rc = RECT::default();
        GetWindowRect(child, &raw mut rc);
        assert_eq!(rc.right - rc.left, 800, "child width after resize");
        assert_eq!(rc.bottom - rc.top, 600, "child height after resize");

        // `set_gui_visibility` → hide/show → the child's own
        // WS_VISIBLE bit flips while the HWND stays alive.
        plugin.set_gui_visibility(false).expect("hide succeeds");
        let style = GetWindowLongW(child, GWL_STYLE).cast_unsigned();
        assert_eq!(style & WS_VISIBLE, 0, "hide clears WS_VISIBLE");
        assert_ne!(IsWindow(child), 0, "hide keeps the child alive");
        plugin.set_gui_visibility(true).expect("show succeeds");
        let style = GetWindowLongW(child, GWL_STYLE).cast_unsigned();
        assert_ne!(style & WS_VISIBLE, 0, "show sets WS_VISIBLE");

        // `set_gui_parent` against a second parent hits the
        // fixture's `gui already embedded` rejection — the host
        // maps the plugin error to PluginFailed and the child stays
        // under the first parent.
        let Err(err) = plugin.set_gui_parent(ParentLease::new(0, parent2 as usize as u64)) else {
            panic!("re-embedding must be rejected by the fixture");
        };
        assert_eq!(err, HostError::PluginFailed);
        assert_eq!(GetParent(child), parent, "rejected reparent keeps parent");

        // `close_gui` → hide + destroy → the child HWND is gone.
        plugin.close_gui().expect("close_gui succeeds");
        assert_eq!(IsWindow(child), 0, "close_gui destroys the child");
        assert!(
            GetWindow(parent, GW_CHILD).is_null(),
            "parent has no child after close"
        );
        // A second close has no GUI to act on — defined Unsupported.
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));

        let _ = DestroyWindow(parent);
        let _ = DestroyWindow(parent2);
    }

    // The instance stays healthy after the GUI session ended.
    let (result, [left, _right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
}

/// Windows-only real-HWND coverage of the Issue #630 editor verbs
/// through the production host bridge + the private
/// `ruviform.editor-ops` seam: `open_gui` attaches the real
/// `WS_CHILD`, then every verb is observed through Win32 — the
/// child title's event-log tokens (`GetWindowTextW`) for
/// `kd:`/`ku:`/`f:`/`fe:`/`po:`/`pc:`, `FindWindowExW` for the
/// `rvf-test-editor-popup-{seq}` surfaces (top-level inventory for
/// `Dialog`, `EnumChildWindows`-equivalent for `ChildWindow`), and
/// `GetFocus()` for the `HostWindow` leg. A supplementary-plane
/// `key` answers `InvalidValue` host-side. Key delivery is synthetic;
/// the focus handoff exercises real Win32 focus without injecting
/// input. `#[ignore]` keeps it out of the default lane — it
/// needs an interactive window station; run with
/// `cargo test -p ruviform-plugin-test-clap --test host_path --
/// --ignored`.
#[cfg(target_os = "windows")]
#[ignore = "requires an interactive Windows window station — real-HWND lane"]
#[expect(unsafe_code, clippy::too_many_lines)]
#[test]
fn editor_verb_surface_over_real_child_hwnd() {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        EnableWindow, GetFocus, IsWindowEnabled,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, FindWindowExW, GW_CHILD, GW_OWNER, GWL_STYLE, GetWindow,
        GetWindowLongW, GetWindowTextW, IsWindow, WS_CHILD, WS_OVERLAPPED, WS_POPUP,
    };

    struct ReenableParent(HWND);
    impl Drop for ReenableParent {
        fn drop(&mut self) {
            // SAFETY: the test owns this parent until after the guard drops.
            unsafe { EnableWindow(self.0, 1) };
        }
    }

    let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
    let editor_class: Vec<u16> = "RuviformClapTestEditor"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let parent = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_OVERLAPPED,
            0,
            0,
            320,
            240,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    assert!(!parent.is_null(), "cannot create a parent HWND");

    let read_title = |hwnd: HWND| -> String {
        let mut buf = [0u16; 256];
        let len = unsafe {
            GetWindowTextW(
                hwnd,
                buf.as_mut_ptr(),
                i32::try_from(buf.len()).unwrap_or(i32::MAX),
            )
        };
        String::from_utf16_lossy(&buf[..usize::try_from(len).unwrap_or_default()])
    };

    let mut plugin = prepared_editor_plugin();
    plugin
        .open_gui(ParentLease::new(0, parent as usize as u64))
        .expect("open_gui attaches the real child HWND");

    unsafe {
        let child: HWND = GetWindow(parent, GW_CHILD);
        assert!(!child.is_null(), "open_gui must create a child HWND");

        // `send_gui_key` down+up 'a' — synthetic verb delivery: the
        // plugin's event log records `kd:`/`ku:` (Win32 VK space
        // `key_code`), never an OS input queue.
        let key_a = GuiKeyEvent {
            direction: GuiKeyDirection::Down,
            key: 'a',
            key_code: 0x41,
            modifiers: GuiModifiers::NONE,
        };
        plugin.send_gui_key(key_a).expect("deliver_key accepts");
        plugin
            .send_gui_key(GuiKeyEvent {
                direction: GuiKeyDirection::Up,
                ..key_a
            })
            .expect("deliver_key accepts");
        // A supplementary-plane `key` cannot be one UTF-16 code
        // unit — `InvalidValue`, not truncation.
        let emoji = GuiKeyEvent {
            direction: GuiKeyDirection::Down,
            key: '\u{1F600}',
            key_code: 0,
            modifiers: GuiModifiers::NONE,
        };
        assert_eq!(plugin.send_gui_key(emoji), Err(HostError::InvalidValue));

        // `set_gui_focus`/`set_gui_focus_target` — `f:`/`fe:` tokens
        // (synthetic delivery; `EditorElement` records intent only).
        plugin.set_gui_focus(true).expect("apply_focus accepts");
        plugin
            .set_gui_focus_target(GuiFocusTarget::EditorElement { element: 7 })
            .expect("apply_focus accepts");
        // A live but disabled container cannot take focus. The editor
        // must not receive a focus-loss notification for a failed handoff.
        assert_eq!(GetFocus(), child);
        assert_ne!(IsWindowEnabled(parent), 0);
        let before = read_title(child);
        let refused = {
            EnableWindow(parent, 0);
            let _restore = ReenableParent(parent);
            assert_ne!(IsWindow(parent), 0);
            assert_eq!(IsWindowEnabled(parent), 0);
            assert_eq!(GetFocus(), child);
            plugin.set_gui_focus_target(GuiFocusTarget::HostWindow)
        };
        assert_ne!(IsWindowEnabled(parent), 0);
        assert_eq!(refused, Err(HostError::PluginFailed));
        assert_eq!(GetFocus(), child);
        assert_eq!(read_title(child), before);

        plugin
            .set_gui_focus_target(GuiFocusTarget::HostWindow)
            .expect("host-window focus accepts");
        assert_eq!(GetFocus(), parent, "focus returns to the container");
        assert_eq!(read_title(child), format!("{before},f:0"));

        // `set_gui_popup(Dialog, open)` — a real `WS_POPUP` titled
        // `rvf-test-editor-popup-{seq}` owned by the editor child's
        // root ancestor (the top-level inventory oracle).
        plugin
            .set_gui_popup(GuiPopupKind::Dialog, true)
            .expect("popup accepts");
        let popup_title: Vec<u16> = "rvf-test-editor-popup-1"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let popup = FindWindowExW(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            editor_class.as_ptr(),
            popup_title.as_ptr(),
        );
        assert!(!popup.is_null(), "Dialog popup must be a live HWND");
        assert_eq!(
            GetWindow(popup, GW_OWNER),
            parent,
            "Dialog popup owned by the editor's root ancestor"
        );
        let popup_style = GetWindowLongW(popup, GWL_STYLE).cast_unsigned();
        assert_ne!(popup_style & WS_POPUP, 0, "popup carries WS_POPUP");
        assert_eq!(popup_style & WS_CHILD, 0, "popup is not a child");
        plugin
            .set_gui_popup(GuiPopupKind::Dialog, false)
            .expect("popup close accepts");
        assert_eq!(IsWindow(popup), 0, "close destroys the popup");

        // `set_gui_popup(ChildWindow)` — a `WS_CHILD` under the
        // editor child (the EnumChildWindows observation point).
        plugin
            .set_gui_popup(GuiPopupKind::ChildWindow, true)
            .expect("child popup accepts");
        let popup_title2: Vec<u16> = "rvf-test-editor-popup-2"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let popup_child = FindWindowExW(
            child,
            std::ptr::null_mut(),
            editor_class.as_ptr(),
            popup_title2.as_ptr(),
        );
        assert!(
            !popup_child.is_null(),
            "ChildWindow popup must exist under the editor child"
        );
        plugin
            .set_gui_popup(GuiPopupKind::ChildWindow, false)
            .expect("child popup close accepts");

        // The child title carries the recorded event log — the
        // `GetWindowTextW` evidence channel (attach-1 generation).
        let title = read_title(child);
        assert_eq!(
            title,
            "rvf-test-editor-attach-1|kd:0061:0041:0000,ku:0061:0041:0000,\
             f:1,fe:7:1,f:0,po:1,pc:1,po:2,pc:2",
            "event log records every delivered verb"
        );

        plugin.close_gui().expect("close_gui succeeds");
        let _ = DestroyWindow(parent);
    }

    let (result, [left, _right]) = drive_block(&mut *plugin, &[]);
    assert!(matches!(
        result.status,
        ruviform_plugin_core::ProcessStatus::Continue
    ));
    assert_eq!(left, vec![0.5_f32; FRAMES]);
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

mod offline_control {
    use super::*;
    const DYNAMIC_INDEX: usize = 6;
    include!("../../ruviform-audio-plugin-bridge/tests/support/offline_chunk_pcm.rs");
}
