//! `plugin-dock-b0-poc` — RF#1726's explicit real-Windows orchestrator and
//! independent observer executable.
//!
//! Normal mode opens one real GPUI main-window dock, runs the A0/L0 dock,
//! production L1 floating, explicit B0 direct-attach, and B1 input-queue
//! detach comparison arms, and writes JSONL evidence. `--observer` is the
//! machine-generated subprocess mode used
//! for independent host/editor responsiveness measurements; it is not a user
//! interface.

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--observer") {
        return match ruviform_plugin_dock_test::b0::observer_main(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("plugin-dock-b0-poc observer: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().is_some_and(|arg| arg == "--a0-fault-helper") {
        return match ruviform_plugin_dock_test::b0::a0_fault_helper_main(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("plugin-dock-b0-poc A0 helper: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let options = match ruviform_plugin_dock_test::b0::Options::parse(&args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("plugin-dock-b0-poc: {error}");
            return ExitCode::from(2);
        }
    };
    match ruviform_plugin_dock_test::b0::run(&options) {
        Ok((pass, fail, unsupported, not_run)) => {
            println!(
                "rf1726 B0 PoC: Pass={pass} Fail={fail} Unsupported={unsupported} NotRun={not_run}"
            );
            if fail == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            eprintln!("plugin-dock-b0-poc: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("plugin-dock-b0-poc: real-window B0 evidence is Windows-only; NotRun on this OS");
    ExitCode::FAILURE
}
