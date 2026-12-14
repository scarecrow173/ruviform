//! RF#1242 C2 Native Dock Phase 1 (Capture feasibility) `PoC` lane —
//! `cargo run -p ruviform-plugin-dock-test --features c2-poc --bin
//! plugin-dock-c2-poc -- [evidence.jsonl]`.
//!
//! Drives the C1.1–C1.7 case sequence on real OS windows and writes
//! per-case JSONL evidence (Requirement / Verification Verdict /
//! Runtime Outcome axes). Manual/opt-in lane — never a CI gate.
//! Artifact resolution: the fixture cdylib + `l1-runner` bin are
//! expected as siblings of this executable (the `cargo build
//! --release` layout); `RVF_C2_PLUGIN_DIR` overrides the directory.

#[cfg(not(windows))]
include!("../c2_poc/not_run.rs");

#[cfg(windows)]
fn main() {
    let evidence = std::env::args().nth(1).map_or_else(
        || std::path::PathBuf::from("evidence/rf1242/phase1-c1-evidence.jsonl"),
        std::path::PathBuf::from,
    );
    match ruviform_plugin_dock_test::c2_poc::run(&evidence) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("plugin-dock-c2-poc: {error}");
            std::process::exit(2);
        }
    }
}
