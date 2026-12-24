//! `ruviform-plugin-vst3-l1-runner` — the VST3-specific L1
//! child-process runner (Issue #114, task
//! `f0fccbd03243:docs/evidence/plugin-l1-evidence.md`).
//!
//! The binary is compile-time fixed: it embeds no factories of its
//! own. It dlopens the workspace-built VST3 fixture cdylib
//! (`{DLL_PREFIX}ruviform_plugin_vst3{DLL_SUFFIX}`) through the `host`
//! bridge, hands the scanned `Vst3PluginFactory`s — the bridge scans
//! only `"Audio Module Class"` entries — to
//! [`ruviform_plugin_export::run`], and serves plugin instances over
//! the L1 wire (one child hosting up to `WIRE_MAX_INSTANCES` of them
//! through `run`'s per-instance registry). Wire v2's `run` takes no
//! argv at all — the v1 `--ruviform-shm-key`/`--ruviform-plugin-id`
//! bootstrap flags moved into the `CreateInstance` payload, and any
//! argument (`--ruviform-*` included) is a usage rejection → exit 2 —
//! so no plugin-path or loader argument exists and
//! `OutOfProcessSpec::args` stays empty except the test-only fault
//! relay described below. `run` selects a factory by
//! `plugin_id` alone — embedding two factories with the same id in one
//! binary is an authoring error (the second is unreachable).
//!
//! ## Test-only drain fault
//!
//! `--ruviform-test-crash-on-second-report-drain <marker>` starts
//! the bare real-ABI fixture child behind a wire relay. The relay
//! kills and reaps that child when the host requests a second report
//! chunk, then records the supplied marker and exits non-successfully.
//! This is never an argument accepted by the product artifact runner.
//!
//! ## Fixture resolution
//!
//! `RUVIFORM_L1_REAL_PLUGIN_DIR` (optional, shell-only env override
//! for out-of-tree fixture layouts — env injection, not an argv
//! extension) → unset: Cargo's final-artifact location
//! (`target/<profile>/`) discovered from the executable path. A
//! resolution or load failure is a defined rejection — a stderr
//! diagnostic + exit 1 before `run` is reached, so no `Hello` frame is
//! sent and the parent's spawn converges to `Err(HostError::Ipc)`
//! instead of hanging.

use std::env;
use std::ffi::OsString;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, ExitCode, Stdio};
use std::thread;

use ruviform_plugin_core::{PluginFactory, wire};
use ruviform_plugin_vst3::host::{Vst3Library, resolve_fixture_path};

/// Optional env override for the fixture directory — the lane's
/// escape hatch for out-of-tree fixture layouts. Never an argv
/// extension: `run`'s argument grammar is untouched.
const PLUGIN_DIR_ENV: &str = "RUVIFORM_L1_REAL_PLUGIN_DIR";

fn main() -> ExitCode {
    // Test/compatibility fixture only: the production artifact runner
    // never recognizes this flag, and the actual ABI child runs bare.
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [flag, marker] = args.as_slice()
        && flag == "--ruviform-test-crash-on-second-report-drain"
    {
        return match report_drain_crash_relay(Path::new(marker)) {
            Ok(()) => ExitCode::from(89),
            Err(error) => {
                eprintln!("real ABI report-drain fault relay: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let path = match fixture_path(env::var_os(PLUGIN_DIR_ENV)) {
        Ok(path) => path,
        Err(reason) => {
            eprintln!("ruviform-plugin-vst3-l1-runner: {reason}");
            return ExitCode::FAILURE;
        }
    };
    let library = match Vst3Library::load(&path) {
        Ok(library) => library,
        Err(error) => {
            eprintln!(
                "ruviform-plugin-vst3-l1-runner: cannot load fixture {}: {error}",
                path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    ruviform_plugin_export::run(
        library
            .factories()
            .into_iter()
            .map(|factory| Box::new(factory) as Box<dyn PluginFactory>)
            .collect(),
    )
}

/// Relay actual ABI child replies, preserving independent asynchronous
/// completions. The standard wire codec flushes each complete frame.
fn relay_replies(child_output: ChildStdout) -> io::Result<()> {
    let mut input = BufReader::new(child_output);
    let mut output = io::stdout().lock();
    let mut decode = Vec::new();
    let mut encode = Vec::new();
    loop {
        match wire::read_message(&mut input, &mut decode) {
            Ok(message) => wire::write_message(&mut output, &message, &mut encode)?,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

/// The host sends its next drain only after decoding/appending the
/// preceding chunk. Intercept that second command before forwarding.
fn relay_until_second_drain(child_input: &mut ChildStdin) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut decode = Vec::new();
    let mut encode = Vec::new();
    let mut drains = 0;
    loop {
        let message = wire::read_message(&mut input, &mut decode)?;
        if matches!(
            message,
            wire::Message::Command {
                cmd: wire::Command::DrainOutputReports,
                ..
            }
        ) {
            drains += 1;
            if drains == 2 {
                return Ok(());
            }
        }
        wire::write_message(child_input, &message, &mut encode)?;
    }
}

/// Test-only wire relay around the real VST3 child. Kill/reap the
/// actual ABI process after the first chunk has been delivered, not
/// by timing a sleep or fabricating a reply. Write the independent
/// marker only on the intended, completed crash path.
fn report_drain_crash_relay(marker: &Path) -> io::Result<()> {
    let mut child = Command::new(env::current_exe()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let mut child_input = child.stdin.take().expect("piped child stdin");
    let child_output = child.stdout.take().expect("piped child stdout");
    let replies = thread::spawn(move || relay_replies(child_output));
    let received = relay_until_second_drain(&mut child_input);
    // Keep stdin open until kill, so the child cannot exit cleanly
    // through EOF while the fault is being established.
    let killed = child.kill();
    drop(child_input);
    let status = child.wait();
    let relayed = replies
        .join()
        .map_err(|_| io::Error::other("reply relay panicked"))?;
    received?;
    killed?;
    if status?.success() {
        return Err(io::Error::other("real ABI child exited successfully"));
    }
    relayed?;
    std::fs::write(marker, b"second-drain-intercepted-real-child-reaped")
}

/// Resolves the fixture cdylib path: `dir_override` (the
/// `RUVIFORM_L1_REAL_PLUGIN_DIR` value when set) wins verbatim;
/// otherwise Cargo's final-artifact location is discovered from the
/// executable path. The file name is the crate's shared convention —
/// [`ruviform_plugin_vst3::host::fixture_lib_name`].
fn fixture_path(dir_override: Option<OsString>) -> Result<PathBuf, String> {
    let dir_override = dir_override.map(PathBuf::from);
    resolve_fixture_path(dir_override.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_plugin_vst3::host::fixture_lib_name;
    use std::path::Path;

    /// The env override is used verbatim — resolution is a plain join,
    /// so an override pointing at an empty dir lands on a nonexistent
    /// file that `Vst3Library::load` then rejects (the exit-1 path).
    #[test]
    fn override_dir_resolves_inside_the_given_dir() {
        let path = fixture_path(Some(OsString::from("fixture-dir")))
            .expect("override resolution cannot fail");
        assert_eq!(path, Path::new("fixture-dir").join(fixture_lib_name()));
    }

    /// Default resolution finds Cargo's workspace-final fixture artifact.
    /// The missing fixture is a failure, never a silent skip (same
    /// convention as the `host` bridge tests).
    #[test]
    fn default_resolution_finds_the_workspace_fixture() {
        let path = fixture_path(None).unwrap_or_else(|reason| {
            panic!(
                "fixture cdylib missing: {reason} — build with `cargo build -p ruviform-plugin-vst3 \
                 --features host` first"
            )
        });
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(fixture_lib_name().as_str())
        );
    }
}
