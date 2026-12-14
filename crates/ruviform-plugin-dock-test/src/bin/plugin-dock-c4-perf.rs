//! Explicit C4 comparison. `RVF_C4_MACHINE` records the Windows build,
//! CPU/GPU, display and DPI. `RVF_C4_SECONDS` is per arm: 60 (default)
//! or 1800 for six 30-minute arms. A completed run is not certification.
//! Build the matching test VST3 L1 runner and cdylib with
//! `--features c3-fixture` in the same release profile.

#[cfg(not(windows))]
include!("../c2_poc/not_run.rs");

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    let Some(output) = std::env::args_os().nth(1) else {
        eprintln!("usage: plugin-dock-c4-perf <new-output.jsonl>");
        return ExitCode::from(2);
    };
    match ruviform_plugin_dock_test::c2_poc::run_perf(std::path::Path::new(&output)) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("C4 probe: {error}");
            ExitCode::FAILURE
        }
    }
}
