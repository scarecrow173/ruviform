//! RF#1242 manual CLAP controls. Success is not a Phase 5 verdict.
#[cfg(windows)]
fn main() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    #[cfg(feature = "c4-device")]
    if args
        .first()
        .is_some_and(|a| a == "--pair" || a == "--pair-device")
    {
        return ruviform_plugin_dock_test::c2_poc::clap::pair(&args);
    }
    #[cfg(feature = "c4-device")]
    if args.first().is_some_and(|a| {
        a == "--interactive"
            || a == "--floating"
            || a == "--observe"
            || a == "--observe-popup"
            || a == "--observe-floating"
    }) {
        return ruviform_plugin_dock_test::c2_poc::clap::interactive(&args);
    }
    #[cfg(feature = "c4-device")]
    if args.first().is_some_and(|a| a == "--exposure") {
        return ruviform_plugin_dock_test::c2_poc::clap::exposure_probe(&args);
    }
    let [path] = args.as_slice() else {
        return Err(
            "usage: plugin-dock-c5-clap OUTPUT.jsonl, or (--interactive | --floating | --pair | --pair-device | --exposure) NEW_DIRECTORY (c4-device)"
                .to_owned(),
        );
    };
    if [
        "--interactive",
        "--floating",
        "--observe",
        "--observe-popup",
        "--observe-floating",
        "--pair",
        "--pair-device",
        "--exposure",
    ]
    .iter()
    .any(|flag| path == *flag)
    {
        return Err("interactive CLAP tests require c4-device".into());
    }
    ruviform_plugin_dock_test::c2_poc::clap::run(std::path::Path::new(path))
}

#[cfg(not(windows))]
fn main() -> Result<(), String> {
    Err("C5.1 and C5.2 NotRun: Windows desktop and WGC required".to_owned())
}
