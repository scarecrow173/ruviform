//! RF#1733 raw performance/RT acquisition executable. It writes evidence only;
//! `audit-rf1733.mjs` is the independent oracle.
use std::process::ExitCode;

#[cfg(all(windows, feature = "c4-device", feature = "b0-poc"))]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "--audio-inventory" {
        return match ruviform_plugin_dock_test::b0::rf1733::audio_inventory() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("rf1733 audio inventory: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if args.len() == 1 && args[0] == "--audio-glitch-control" {
        return match ruviform_plugin_dock_test::b0::rf1733::audio_glitch_control() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("rf1733 audio glitch control: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let options = match ruviform_plugin_dock_test::b0::rf1733::Options::parse(&args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("plugin-dock-b0-perf-rf1733: {error}");
            return ExitCode::from(2);
        }
    };
    match ruviform_plugin_dock_test::b0::rf1733::run(&options) {
        Ok(()) => {
            eprintln!("rf1733 acquisition complete; run the independent auditor");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("rf1733 acquisition: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(windows, feature = "c4-device", feature = "b0-poc")))]
fn main() -> ExitCode {
    eprintln!("plugin-dock-b0-perf-rf1733 requires Windows with b0-poc,c4-device features");
    ExitCode::from(2)
}
