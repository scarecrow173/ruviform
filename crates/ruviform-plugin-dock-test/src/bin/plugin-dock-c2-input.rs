//! `plugin-dock-c2-input` — RF#1242 C2 Native Dock Phase 2
//! (Interaction fidelity) slice 1: input-delivery observation under
//! dock-occlusion concealment.
//!
//! Drives a real L1 `test_editor` child through the production
//! `PluginHost`, conceals its container behind the test-only dock
//! surface (same concealment as Phase 1), then measures which input
//! reaches the plugin: wire `SendGuiKey`/focus/popup verbs versus
//! real OS input (`SendInput`, `PostMessage` controls) observed via
//! the fixture's opt-in `RVF_TEST_EDITOR_INPUT_LOG` recorder and the
//! dock's input journal. Writes JSONL evidence rows with independent
//! Requirement / Verification Verdict / Runtime Outcome axes per
//! `evidence/rf1242/poc-phase0-plan.md` §5 C2.x.
//!
//! Usage: `plugin-dock-c2-input [evidence.jsonl]` (default
//! `evidence/rf1242/phase2-c2-evidence.jsonl`; the child-side raw
//! message log lands beside it as `phase2-c2-child-input.jsonl`).
//! Build the fixture first:
//! `cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner`.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::ExitCode;

#[cfg(not(windows))]
include!("../c2_poc/not_run.rs");

#[cfg(windows)]
fn main() -> ExitCode {
    let evidence = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from("evidence/rf1242/phase2-c2-evidence.jsonl"),
        PathBuf::from,
    );
    match ruviform_plugin_dock_test::c2_poc::run_input(&evidence) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            eprintln!("plugin-dock-c2-input: {e}");
            ExitCode::FAILURE
        }
    }
}
