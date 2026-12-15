//! `plugin-dock-c3-lifecycle` — RF#1242 C2 Native Dock Phase 3
//! (Lifecycle / Isolation) entry slice: plugin process crash, plugin
//! process hang, editor thread hang, and editor open failure.
//!
//! Drives a real L1 `test_editor` child through the production
//! `PluginHost` on a dedicated out-of-process route, arms the
//! fixture's `Fault` parameter (or the test-only editor env hooks)
//! per case, and records independent Requirement / Verification
//! Verdict / Runtime Outcome axes to JSONL evidence per
//! #1242 (Phase 0) §7 C3.1–C3.4. The test-only
//! Win32 dock surface runs on its own UI thread so host-UI
//! responsiveness is measured independently of the lane's blocking
//! plugin commands.
//!
//! Usage: `plugin-dock-c3-lifecycle [evidence.jsonl]` (default
//! `evidence/rf1242/phase3-lifecycle-evidence.jsonl`). Build the
//! fixture first:
//! `cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner`.
//!
//! Set `RVF_C3_EXTENDED=1` for C3.3 stale display and C3.5–8/10–13.
//! Use a clean output path and a matching fixture built with
//! `--features c3-fixture` instead of `l1-runner`, on an interactive
//! Windows x64 desktop with space for two unobscured docks.
//!
//! Separate from extended C3: build with `c4-device`, then pass
//! `--pair-replacement NEW_OUTPUT_DIRECTORY` to run just the controlled
//! two-instance replacement probe. Do not interact with its windows.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::ExitCode;

#[cfg(not(windows))]
mod unsupported {
    include!("../c2_poc/not_run.rs");

    pub(super) fn run() -> std::process::ExitCode {
        main()
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    if pair_mode() {
        eprintln!("NotRun: pair replacement requires interactive Windows x64");
        return std::process::ExitCode::from(2);
    }
    unsupported::run()
}

fn pair_mode() -> bool {
    std::env::args_os().nth(1).is_some_and(|arg| {
        arg == "--pair-replacement" || arg == "--pair-replacement-device" || arg == "--observe"
    })
}

#[cfg(windows)]
fn main() -> ExitCode {
    if pair_mode() {
        #[cfg(feature = "c4-device")]
        return match ruviform_plugin_dock_test::c2_poc::run_pair_replacement() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("pair replacement: {error}");
                ExitCode::FAILURE
            }
        };
        #[cfg(not(feature = "c4-device"))]
        {
            eprintln!("NotRun: pair replacement needs --features c4-device");
            return ExitCode::from(2);
        }
    }
    let evidence = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from("evidence/rf1242/phase3-lifecycle-evidence.jsonl"),
        PathBuf::from,
    );
    match ruviform_plugin_dock_test::c2_poc::run_lifecycle(&evidence) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            eprintln!("plugin-dock-c3-lifecycle: {e}");
            ExitCode::FAILURE
        }
    }
}
