//! Opt-in HWND reuse observer. An unavailable trigger is not a passing test.
use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(all(windows, feature = "c2-poc"))]
    {
        match ruviform_plugin_dock_test::c2_poc::run_hwnd_reuse_probe() {
            Ok(code) => ExitCode::from(code),
            Err(problem) => {
                eprintln!("InvalidOrIncomplete: {problem}");
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(all(windows, feature = "c2-poc")))]
    {
        eprintln!("NotRun: requires interactive Windows with --features c2-poc");
        ExitCode::from(2)
    }
}
