//! Shared scan-only launch grammar and bounded metadata. This scan-only grammar has no tail declaration or instance-creation path.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, Prefix};

use crate::{ArtifactSha256, L1ArtifactLaunch, descriptor::sha256_bounded_reader, wire};

const MODE: &str = "--ruviform-plugin-scan-only-runner-sha256";
const LEGACY_ARG_COUNT: usize = 6;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CLASSES: usize = 256;
const MAX_FIELD_BYTES: usize = 1_024;
const MAX_TEXT_BYTES: usize = 64 * 1024;

/// Nonzero scan-only exit codes. Ordinary artifact mode keeps all old codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
#[repr(u8)]
pub enum ScanExit {
    /// Invalid scan-only argv.
    Usage = 64,
    /// Selected artifact unreadable or not one bounded regular file.
    InvalidArtifact = 65,
    /// Selected artifact digest or adapter-observed digest did not match.
    ArtifactMismatch = 66,
    /// Requested, runner and adapter-observed ABI did not agree.
    AdapterMismatch = 67,
    /// Configured trusted runner hash did not match its file.
    RunnerMismatch = 68,
    /// The module yielded no supported classes.
    Unsupported = 69,
    /// Invalid command, response or metadata.
    InvalidReply = 70,
    /// Pipe or scoped process I/O failed.
    Transport = 71,
}

impl ScanExit {
    /// Interpret a defined scan-only child exit status.
    #[must_use]
    pub const fn from_code(code: i32) -> Option<Self> {
        match code {
            64 => Some(Self::Usage),
            65 => Some(Self::InvalidArtifact),
            66 => Some(Self::ArtifactMismatch),
            67 => Some(Self::AdapterMismatch),
            68 => Some(Self::RunnerMismatch),
            69 => Some(Self::Unsupported),
            70 => Some(Self::InvalidReply),
            71 => Some(Self::Transport),
            _ => None,
        }
    }
}

/// Canonical existing artifact argv followed by the opt-in scan-only suffix.
#[must_use]
pub fn runner_args(launch: &L1ArtifactLaunch, runner_sha256: &ArtifactSha256) -> Vec<OsString> {
    let mut args = launch.runner_args();
    args.extend([OsString::from(MODE), OsString::from(runner_sha256.as_str())]);
    args
}

/// Distinguish explicitly selected scan mode without changing six-arg parsing.
#[must_use]
pub fn requests_scan_only(args: &[OsString]) -> bool {
    args.get(LEGACY_ARG_COUNT).is_some_and(|flag| flag == MODE)
}

/// Parse scan-only argv; no fallback to other files or modes.
///
/// # Errors
///
/// Returns Usage for a malformed suffix or ordinary artifact arguments.
pub fn parse_runner_args(
    mut args: Vec<OsString>,
) -> Result<(L1ArtifactLaunch, ArtifactSha256), ScanExit> {
    if args.len() != LEGACY_ARG_COUNT + 2 || !requests_scan_only(&args) {
        return Err(ScanExit::Usage);
    }
    let build = args
        .pop()
        .as_deref()
        .and_then(OsStr::to_str)
        .and_then(|digest| ArtifactSha256::new(digest).ok())
        .ok_or(ScanExit::Usage)?;
    args.truncate(LEGACY_ARG_COUNT);
    let launch = L1ArtifactLaunch::parse_runner_args(args).map_err(|_| ScanExit::Usage)?;
    Ok((launch, build))
}

/// Open one absolute, bounded regular file without directory or PATH search.
/// A final symlink is not accepted. This is not an OS file permission sandbox.
///
/// # Errors
///
/// Returns I/O errors and rejects relative, traversal, namespace and non-file selections.
pub fn open_scan_file(path: &Path) -> io::Result<File> {
    fn check(metadata: &std::fs::Metadata) -> io::Result<()> {
        if metadata.is_file() && metadata.len() <= MAX_FILE_BYTES {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected bounded regular file",
            ))
        }
    }

    let local = match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        _ => !cfg!(windows),
    };
    if !local || !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected explicit local absolute file",
        ));
    }
    check(&std::fs::symlink_metadata(path)?)?;
    let file = File::open(path)?;
    check(&file.metadata()?)?;
    Ok(file)
}

/// Measure the bytes, including a read-side bound independent of file metadata.
///
/// # Errors
///
/// Returns read errors or rejects content above the scan size limit.
pub fn measure_scan_bytes(input: impl Read) -> io::Result<ArtifactSha256> {
    ArtifactSha256::new(sha256_bounded_reader(input, MAX_FILE_BYTES)?).map_err(io::Error::other)
}

/// Validate whole candidate metadata; rows grant no module load authority.
#[must_use]
pub fn valid_descriptors(rows: &[wire::Descriptor]) -> bool {
    if rows.is_empty() || rows.len() > MAX_CLASSES {
        return false;
    }
    let mut ids = BTreeSet::new();
    let mut bytes = 0;
    for row in rows {
        if row.id.trim().is_empty() || !ids.insert(&row.id) || row.features.len() > MAX_CLASSES {
            return false;
        }
        for field in [&row.id, &row.name, &row.vendor, &row.version]
            .into_iter()
            .chain(&row.features)
        {
            if field.len() > MAX_FIELD_BYTES || field.chars().any(char::is_control) {
                return false;
            }
            bytes += field.len();
            if bytes > MAX_TEXT_BYTES {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AdapterIdentity, sha256_hex};

    #[test]
    fn scan_argv_is_separate_from_normal_artifact_argv() {
        let launch = L1ArtifactLaunch::new(
            "/owned-fixture",
            ArtifactSha256::new("a".repeat(64)).unwrap(),
            AdapterIdentity::new("vst3").unwrap(),
        );
        let build = ArtifactSha256::new("b".repeat(64)).unwrap();
        let normal = launch.runner_args();
        let scan = runner_args(&launch, &build);
        assert_eq!(&scan[..LEGACY_ARG_COUNT], normal.as_slice());
        assert!(!requests_scan_only(&normal));
        assert!(L1ArtifactLaunch::parse_runner_args(scan.clone()).is_err());
        assert_eq!(parse_runner_args(scan), Ok((launch, build)));
    }

    #[test]
    fn bounded_file_digest_preserves_sha256_padding() {
        const TWO_BLOCK: &str = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        for bytes in [
            0, 1, 55, 56, 63, 64, 65, 119, 120, 127, 128, 129, 8191, 8192, 8193,
        ] {
            let fixture = vec![0x5a; bytes];
            let observed = measure_scan_bytes(fixture.as_slice()).unwrap();
            assert_eq!(
                observed.as_str(),
                sha256_hex(&fixture),
                "fixture length {bytes}"
            );
        }
        assert_eq!(
            measure_scan_bytes("abc".as_bytes()).unwrap().as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            measure_scan_bytes(TWO_BLOCK.as_bytes()).unwrap().as_str(),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert!(sha256_bounded_reader("abcd".as_bytes(), 3).is_err());
    }
}
