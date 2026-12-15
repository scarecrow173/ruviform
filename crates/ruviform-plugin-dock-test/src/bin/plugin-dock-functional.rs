//! Opt-in, operator-driven VST3 WGC + WASAPI control. Not a Docked capability verdict.
fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    {
        match ruviform_plugin_dock_test::c2_poc::run_functional() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("functional: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("NotRun: interactive Windows x64 desktop required");
        std::process::ExitCode::from(2)
    }
}
