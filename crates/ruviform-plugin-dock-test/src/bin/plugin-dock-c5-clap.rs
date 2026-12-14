//! RF#1242 manual CLAP controls. Success is not a Phase 5 verdict.
#[cfg(windows)]
fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err("usage: plugin-dock-c5-clap OUTPUT.jsonl (new file)".to_owned());
    };
    ruviform_plugin_dock_test::c2_poc::clap::run(std::path::Path::new(&path))
}

#[cfg(not(windows))]
fn main() -> Result<(), String> {
    Err("C5.1 and C5.2 NotRun: Windows desktop and WGC required".to_owned())
}
