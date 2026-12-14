//! #1242: actual Windows device trace, never the paced comparison.
//! Produces evidence, not a technical or product acceptance verdict.
use std::process::ExitCode;

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("NotRun: requires interactive Windows with a shared WASAPI endpoint.");
    ExitCode::from(2)
}

#[cfg(windows)]
fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(dir), None) = (args.next(), args.next()) else {
        eprintln!("usage: plugin-dock-c4-device <new-output-directory>");
        return ExitCode::from(2);
    };
    match ruviform_plugin_dock_test::c2_poc::run_device(std::path::Path::new(&dir)) {
        Ok(()) => {
            eprintln!("Trace complete. Run the independent auditor; this is not a Dock verdict.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("C4 native: {error}");
            ExitCode::FAILURE
        }
    }
}
