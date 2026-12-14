// The binaries are feature-selectable on Linux for compile coverage only.
// Never write to the historical default evidence path or report success.
fn main() -> std::process::ExitCode {
    let row = serde_json::json!({
        "ts_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
        "case": "environment", "sub": env!("CARGO_BIN_NAME"), "requirement": "Required",
        "verdict": "NotRun", "runtime": null, "metrics": {"os":std::env::consts::OS},
        "detail":"Requires interactive Windows and the real L1 test_editor fixture."
    });
    eprintln!("{row}");
    if let Some(path) = std::env::args_os().nth(1) {
        use std::io::Write;
        if let Err(error) = std::fs::File::create_new(path).and_then(|mut file| writeln!(file, "{row}")) {
            eprintln!("could not create new evidence: {error}");
            return std::process::ExitCode::from(2);
        }
    }
    std::process::ExitCode::FAILURE
}
