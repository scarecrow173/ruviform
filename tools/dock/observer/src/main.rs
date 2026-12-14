fn main() -> std::process::ExitCode {
    match plugin_dock_observer::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("observer: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
