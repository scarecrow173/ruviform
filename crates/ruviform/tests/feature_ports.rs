#[test]
fn package_identity() {
    assert_eq!(env!("CARGO_PKG_NAME"), "ruviform");
}

#[cfg(feature = "ui")]
#[test]
fn ui_is_unmounted() {
    use ruviform::ui::{
        docking::ViewInstanceId,
        view::{AttachEpochAllocator, ViewHost},
    };
    assert!(ViewInstanceId::new(0).is_none());
    let host = ViewHost::new(
        ViewInstanceId::new(1).unwrap(),
        AttachEpochAllocator::new().mint(),
    );
    assert_eq!(host.generation(), 0);
    assert!(host.spec().is_none());
}
#[cfg(feature = "visualization")]
#[test]
fn viz_is_independent() {
    let _: fn(ruviform::ui::visualization::FrameGrid) -> ruviform_viz::FrameGrid =
        std::convert::identity;
}
#[cfg(feature = "script")]
#[test]
fn script_is_neutral() {
    use ruviform::script::{ScriptAnalyzer, ScriptBackend};
    fn require<B: ScriptBackend + ?Sized, A: ScriptAnalyzer + ?Sized>() {}
    require::<dyn ScriptBackend, dyn ScriptAnalyzer>();
}
#[cfg(feature = "script-luau")]
#[test]
fn luau_implements_ports() {
    use ruviform::{
        adapters::luau::{LuauAnalyzer, LuauBackend},
        script::{ScriptAnalyzer, ScriptBackend},
    };
    fn require<B: ScriptBackend, A: ScriptAnalyzer>() {}
    require::<LuauBackend, LuauAnalyzer>();
}
#[cfg(feature = "codec-wav")]
#[test]
fn wav_is_mux_only() {
    let c = ruviform::media::codec::wav::capabilities();
    assert!(c.can_mux() && !c.can_demux());
}
#[cfg(feature = "audio-device")]
#[test]
fn audio_device_implements_port() {
    fn require<T: ruviform::audio::device::DeviceEnumerator>() {}
    require::<ruviform::adapters::audio::Host>();
}
#[cfg(feature = "midi-device")]
#[test]
fn midi_device_implements_ports() {
    use ruviform::music::midi::{MidiInputEnumerator, MidiOutputEnumerator};
    fn require<T: MidiInputEnumerator + MidiOutputEnumerator>() {}
    require::<ruviform::adapters::midi::SystemBackend>();
}
#[cfg(feature = "plugin-clap")]
#[test]
fn clap_types_are_original() {
    use ruviform::adapters::clap as api;
    use ruviform_plugin_clap::host as owner;
    let _: fn(api::ClapLibrary) -> owner::ClapLibrary = std::convert::identity;
    let _: fn(api::ClapPluginFactory) -> owner::ClapPluginFactory = std::convert::identity;
    let _: fn(api::ClapHostError) -> owner::ClapHostError = std::convert::identity;
}
#[cfg(feature = "plugin-vst3")]
#[test]
fn vst3_types_are_original() {
    use ruviform::adapters::vst3 as api;
    use ruviform_plugin_vst3::host as owner;
    let _: fn(api::Vst3Library) -> owner::Vst3Library = std::convert::identity;
    let _: fn(api::Vst3PluginFactory) -> owner::Vst3PluginFactory = std::convert::identity;
    let _: fn(api::Vst3HostError) -> owner::Vst3HostError = std::convert::identity;
}
#[cfg(all(feature = "plugin-vst3", feature = "plugin-clap"))]
#[test]
fn no_registration_side_effects() {
    use ruviform::plugin::host::{HostCommand, HostReply, PluginHost};
    assert!(
        matches!(PluginHost::new().execute(HostCommand::Scan),Ok(HostReply::Scanned(d)) if d.is_empty())
    );
}
