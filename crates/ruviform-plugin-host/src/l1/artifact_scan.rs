//! One explicit artifact, one child-scoped Scan, one cleanly reaped process.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ruviform_plugin_core::scan_artifact::{
    self, ScanExit, measure_scan_bytes, open_scan_file, valid_descriptors,
};
use ruviform_plugin_core::wire::{self, Message, Reply};
use ruviform_plugin_core::{
    AdapterIdentity, ArtifactSha256, L1ArtifactLaunch, OwnedPluginDescriptor,
};

use super::diag::{Poll, poll_pipe};

const QUANTUM: Duration = Duration::from_millis(10);
const SEQ: u64 = 0;
const CHILD_SCOPE: u32 = wire::WIRE_INSTANCE_NONE;

/// Owned scan metadata, with no instance or permission to load a module.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactScanReport {
    /// Host-measured SHA checked independently against the child's adapter.
    pub artifact_sha256: ArtifactSha256,
    /// ABI checked against the trusted runner and its adapter observations.
    pub adapter_identity: AdapterIdentity,
    /// The validated hash of the exact runner image, not just a crate version.
    pub runner_sha256: ArtifactSha256,
    /// Class metadata in the adapter's order.
    pub descriptors: Vec<OwnedPluginDescriptor>,
}

/// Typed scan-only failures; every failed scan discards all candidate metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArtifactScanError {
    /// The explicit trusted runner is missing, unusable or lacks scan mode.
    Unavailable,
    /// The selected path is unreadable or not one bounded regular file.
    InvalidArtifact,
    /// The digest of the artifact measured by the host or child did not match.
    ArtifactMismatch,
    /// The trusted runner or observed adapter ABI was not requested.
    AdapterMismatch,
    /// The runner image differs from its configured build pin.
    RunnerMismatch,
    /// The adapter could not enumerate supported classes for the module.
    Unsupported,
    /// Invalid frame, correlation, metadata or unexpected clean EOF.
    InvalidReply,
    /// The child exited abnormally; an OS signal may have no code.
    Crashed(Option<i32>),
    /// Pipe or directly launched child I/O failed.
    Transport,
    /// This transaction's single absolute deadline was reached.
    TimedOut,
    /// Cancellation was observed.
    Cancelled,
}

impl std::fmt::Display for ArtifactScanError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "explicit artifact scan: {self:?}")
    }
}

impl std::error::Error for ArtifactScanError {}

/// Scan one explicit module in an exact, caller-configured trusted runner.
///
/// Non-RT, non-UI worker only. The pinned absolute runner must come from a
/// trusted installation, not the plugin. A file digest is not a file lock,
/// an authorization, or an OS filesystem or network security sandbox.
/// No module or runner lookup, fallback or registry is performed.
///
/// The same deadline governs hashing, Hello, Scan, EOF and process exit.
/// Set cancellation with release ordering. In-progress kernel I/O and
/// reaping are not preempted. Only the directly started child is owned.
///
/// # Errors
///
/// Returns a typed selection, provenance, protocol or process failure.
/// No instance, transport or partial metadata survives such a failure.
pub fn scan_artifact_once(
    trusted_runner: &Path,
    expected_runner_sha256: &ArtifactSha256,
    selection: &L1ArtifactLaunch,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<ArtifactScanReport, ArtifactScanError> {
    let control = ScanControl {
        deadline,
        cancelled,
    };
    let runner_sha256 = measure(trusted_runner, control, ArtifactScanError::Unavailable)?;
    if &runner_sha256 != expected_runner_sha256 {
        return Err(ArtifactScanError::RunnerMismatch);
    }
    let artifact_sha256 = measure(
        selection.artifact_path(),
        control,
        ArtifactScanError::InvalidArtifact,
    )?;
    if &artifact_sha256 != selection.artifact_sha256() {
        return Err(ArtifactScanError::ArtifactMismatch);
    }
    control.remaining()?;
    let child = Command::new(trusted_runner)
        .args(scan_artifact::runner_args(
            selection,
            expected_runner_sha256,
        ))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| control.failure(ArtifactScanError::Unavailable))?;
    let mut child = ReapedChild(child);
    let rows = exchange(&mut child.0, control)?;
    control.remaining()?;
    Ok(ArtifactScanReport {
        artifact_sha256,
        adapter_identity: selection.adapter_identity().clone(),
        runner_sha256,
        descriptors: rows.into_iter().map(OwnedPluginDescriptor::from).collect(),
    })
}

#[derive(Clone, Copy)]
struct ScanControl<'a> {
    deadline: Instant,
    cancelled: &'a AtomicBool,
}

impl ScanControl<'_> {
    fn remaining(self) -> Result<Duration, ArtifactScanError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(ArtifactScanError::Cancelled);
        }
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or(ArtifactScanError::TimedOut)
    }

    fn io_slice(self) -> io::Result<Duration> {
        self.remaining()
            .map(|remaining| remaining.min(QUANTUM))
            // Interrupted is retried by read_exact and cannot signal cancel.
            .map_err(|reason| io::Error::new(io::ErrorKind::ConnectionAborted, reason))
    }

    fn failure(self, otherwise: ArtifactScanError) -> ArtifactScanError {
        self.remaining().err().unwrap_or(otherwise)
    }
}

struct CheckedFile<'a>(File, ScanControl<'a>);

impl Read for CheckedFile<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.1.io_slice()?;
        self.0.read(bytes)
    }
}

fn measure(
    path: &Path,
    control: ScanControl<'_>,
    invalid: ArtifactScanError,
) -> Result<ArtifactSha256, ArtifactScanError> {
    control.remaining()?;
    let file = open_scan_file(path).map_err(|_| control.failure(invalid))?;
    let digest =
        measure_scan_bytes(CheckedFile(file, control)).map_err(|_| control.failure(invalid))?;
    control.remaining()?;
    Ok(digest)
}

struct CheckedPipe<'a>(ChildStdout, ScanControl<'a>);

impl Read for CheckedPipe<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        loop {
            match poll_pipe(&self.0, self.1.io_slice()?) {
                Poll::Data(available) => {
                    let capacity = bytes.len();
                    return self
                        .0
                        .read(&mut bytes[..available.unwrap_or(capacity).min(capacity)]);
                }
                Poll::Eof => return Ok(0),
                Poll::Idle => {}
                Poll::Error => return Err(io::Error::other("scan child pipe readiness failed")),
            }
        }
    }
}

fn frame(
    input: &mut CheckedPipe<'_>,
    buffer: &mut Vec<u8>,
) -> Result<Option<Message>, ArtifactScanError> {
    match wire::read_frame(input, buffer) {
        Ok(false) => Ok(None),
        Ok(true) => wire::decode(buffer)
            .map(Some)
            .map_err(|_| ArtifactScanError::InvalidReply),
        Err(error) => Err(input.1.failure(match error.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
                ArtifactScanError::InvalidReply
            }
            _ => ArtifactScanError::Transport,
        })),
    }
}

fn exchange(
    child: &mut Child,
    control: ScanControl<'_>,
) -> Result<Vec<wire::Descriptor>, ArtifactScanError> {
    let mut input = CheckedPipe(
        child.stdout.take().ok_or(ArtifactScanError::Transport)?,
        control,
    );
    let mut buffer = Vec::new();
    match frame(&mut input, &mut buffer)? {
        Some(Message::Hello {
            version: wire::WIRE_VERSION,
            capabilities: 0,
        }) => {}
        Some(_) => return Err(ArtifactScanError::InvalidReply),
        None => return Err(unexpected_exit(child, control)),
    }

    control.remaining()?;
    let mut output = child.stdin.take().ok_or(ArtifactScanError::Transport)?;
    // A single bounded frame into the otherwise unused stdin pipe.
    wire::write_message(
        &mut output,
        &Message::Command {
            seq: SEQ,
            instance: CHILD_SCOPE,
            cmd: wire::Command::Scan,
        },
        &mut buffer,
    )
    .map_err(|_| control.failure(ArtifactScanError::Transport))?;
    drop(output);

    let reply = frame(&mut input, &mut buffer)?.ok_or_else(|| unexpected_exit(child, control))?;
    let Message::Reply {
        seq: SEQ,
        instance: CHILD_SCOPE,
        result: Ok(Reply::Scanned(rows)),
    } = reply
    else {
        return Err(ArtifactScanError::InvalidReply);
    };
    if !valid_descriptors(&rows) || frame(&mut input, &mut buffer)?.is_some() {
        return Err(ArtifactScanError::InvalidReply);
    }
    let status = wait_exit(child, control)?;
    if status.success() {
        Ok(rows)
    } else {
        Err(classify_exit(status))
    }
}

fn wait_exit(child: &mut Child, control: ScanControl<'_>) -> Result<ExitStatus, ArtifactScanError> {
    loop {
        let remaining = control.remaining()?;
        if let Some(status) = child.try_wait().map_err(|_| ArtifactScanError::Transport)? {
            control.remaining()?;
            return Ok(status);
        }
        thread::sleep(remaining.min(QUANTUM));
    }
}

fn unexpected_exit(child: &mut Child, control: ScanControl<'_>) -> ArtifactScanError {
    match wait_exit(child, control) {
        Ok(status) if status.success() => ArtifactScanError::InvalidReply,
        Ok(status) => classify_exit(status),
        Err(error) => error,
    }
}

fn classify_exit(status: ExitStatus) -> ArtifactScanError {
    match status.code().and_then(ScanExit::from_code) {
        Some(ScanExit::Usage) => ArtifactScanError::Unavailable,
        Some(ScanExit::InvalidArtifact) => ArtifactScanError::InvalidArtifact,
        Some(ScanExit::ArtifactMismatch) => ArtifactScanError::ArtifactMismatch,
        Some(ScanExit::AdapterMismatch) => ArtifactScanError::AdapterMismatch,
        Some(ScanExit::RunnerMismatch) => ArtifactScanError::RunnerMismatch,
        Some(ScanExit::Unsupported) => ArtifactScanError::Unsupported,
        Some(ScanExit::InvalidReply) => ArtifactScanError::InvalidReply,
        Some(ScanExit::Transport) => ArtifactScanError::Transport,
        _ if status.code() == Some(2) => ArtifactScanError::Unavailable,
        _ => ArtifactScanError::Crashed(status.code()),
    }
}

struct ReapedChild(Child);

impl Drop for ReapedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
