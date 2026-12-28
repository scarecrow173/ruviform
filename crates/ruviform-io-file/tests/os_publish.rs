//! Real-filesystem integration tests for the OS backend (IO-IMP-02).
//!
//! Everything here exercises the real `OsFileOps` path through the
//! public `StagedFile`/`SealedFile` API on a real filesystem (a unique
//! workdir under `ruviform_test_support::test_tmp_dir()`). Inducible failures
//! (existing destination, directory destination, missing parent,
//! exclusive-share/read-only directory) are exercised for real;
//! failures that cannot be induced safely in CI (mid-publish
//! ambiguity, transport-level indeterminacy) stay covered by the
//! fault-injection mock in `src/staged.rs`.
//!
//! The multi-process `CreateNew` contention test spawns copies of
//! this test binary which re-run `child_create_new_once` — a
//! `#[ignore]`d entry point — coordinated by a gate file.

use ruviform_io_file::{
    Durability, DurabilityEvidence, FileErrorKind, PublishEffect, PublishFailureKind, PublishMode,
    PublishOptions, PublishPhase, StagedFile, TempState,
};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------
// Helpers
// ------------------------------------------------------------------

/// A unique, real filesystem workdir for one test.
fn workdir(tag: &str) -> PathBuf {
    let dir = ruviform_test_support::test_tmp_dir().join(format!(
        "rvf-ospub-{tag}-{}-{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    fs::create_dir_all(&dir).expect("workdir");
    dir
}

/// Removes the workdir (and any leftover files) on drop.
struct DirGuard(PathBuf);

impl DirGuard {
    fn new(dir: PathBuf) -> Self {
        Self(dir)
    }
}

impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn opts(mode: PublishMode, durability: Durability) -> PublishOptions {
    PublishOptions::new(mode, durability)
}

fn staged_at(dest: &Path, payload: &[u8]) -> StagedFile {
    let mut staged = StagedFile::create(dest).expect("create");
    staged.write_all(payload).expect("write");
    staged
}

/// Temp files staged by the backend inside `dir`.
fn temp_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .expect("read_dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().contains(".rvf-tmp-"))
        })
        .collect()
}

// ------------------------------------------------------------------
// Happy-path publish + durability evidence
// ------------------------------------------------------------------

#[test]
fn publish_create_new_file_and_directory_sync() {
    let dir = workdir("full");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("out.bin");
    let sealed = staged_at(&dest, b"payload-1234").seal();
    let receipt = sealed
        .publish(opts(
            PublishMode::CreateNew,
            Durability::FileAndDirectorySync,
        ))
        .expect("publish");
    assert_eq!(
        receipt.durability(),
        DurabilityEvidence::FileAndDirectorySynced
    );
    assert_eq!(receipt.temp_state(), TempState::Absent);
    assert_eq!(receipt.destination(), dest.as_path());
    assert_eq!(fs::read(&dest).unwrap(), b"payload-1234");
    assert!(temp_files(&dir).is_empty(), "no temp leftovers");
}

#[test]
fn publish_file_sync_reports_file_evidence() {
    let dir = workdir("filesync");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("f.bin");
    let receipt = staged_at(&dest, b"abc")
        .seal()
        .publish(opts(PublishMode::CreateNew, Durability::FileSync))
        .expect("publish");
    assert_eq!(receipt.durability(), DurabilityEvidence::FileSynced);
    assert_eq!(fs::read(&dest).unwrap(), b"abc");
}

#[test]
fn publish_best_effort_reports_no_evidence() {
    let dir = workdir("besteffort");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("be.bin");
    let receipt = staged_at(&dest, b"be")
        .seal()
        .publish(opts(PublishMode::Replace, Durability::BestEffort))
        .expect("publish");
    assert_eq!(receipt.durability(), DurabilityEvidence::None);
    assert_eq!(fs::read(&dest).unwrap(), b"be");
}

#[test]
fn publish_best_effort_visibility_still_atomic_primitive() {
    // BestEffort relaxes the *requirement*, not the mechanism: the
    // adapter still uses the atomic primitive, so the publish simply
    // succeeds.
    let dir = workdir("be-vis");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("bev.bin");
    let receipt = staged_at(&dest, b"v")
        .seal()
        .publish(
            opts(PublishMode::CreateNew, Durability::BestEffort)
                .with_visibility(ruviform_io_file::VisibilityRequirement::BestEffort),
        )
        .expect("publish");
    assert_eq!(receipt.durability(), DurabilityEvidence::None);
}

// ------------------------------------------------------------------
// Readback + write/seek surface
// ------------------------------------------------------------------

#[test]
fn readback_reads_staged_object_and_seeks() {
    let dir = workdir("readback");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("rb.bin");
    let mut staged = StagedFile::create(&dest).expect("create");
    staged.write_all(b"hello").expect("write");
    staged.seek(SeekFrom::Start(0)).expect("seek");
    staged.write_all(b"HE").expect("overwrite");
    let mut sealed = staged.seal();
    {
        let mut back = sealed.open_readback().expect("readback");
        let mut s = String::new();
        back.read_to_string(&mut s).expect("read");
        assert_eq!(s, "HEllo");
        let end = back.seek(SeekFrom::End(-1)).expect("seek end");
        assert_eq!(end, 4);
        let mut last = [0u8; 1];
        back.read_exact(&mut last).expect("read last");
        assert_eq!(last, [b'o']);
    }
    sealed
        .publish(opts(PublishMode::Replace, Durability::BestEffort))
        .expect("publish");
    assert_eq!(fs::read(&dest).unwrap(), b"HEllo");
}

#[test]
fn sparse_write_beyond_end_zero_fills() {
    let dir = workdir("sparse");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("sp.bin");
    let mut staged = StagedFile::create(&dest).expect("create");
    staged.write_all(b"A").expect("write");
    staged.seek(SeekFrom::Start(4)).expect("seek");
    staged.write_all(b"B").expect("write");
    staged
        .seal()
        .publish(opts(PublishMode::Replace, Durability::BestEffort))
        .expect("publish");
    assert_eq!(fs::read(&dest).unwrap(), [b'A', 0, 0, 0, b'B']);
}

// ------------------------------------------------------------------
// CreateNew / Replace semantics + inducible failures
// ------------------------------------------------------------------

#[test]
fn create_new_refuses_existing_destination() {
    let dir = workdir("exists");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("keep.bin");
    fs::write(&dest, b"original").expect("seed dest");
    let mut failure = staged_at(&dest, b"replacement")
        .seal()
        .publish(opts(PublishMode::CreateNew, Durability::FileSync))
        .expect_err("must refuse existing dest");
    assert_eq!(failure.kind(), PublishFailureKind::DestinationExists);
    assert_eq!(failure.effect(), PublishEffect::NotPublished);
    assert_eq!(failure.phase(), PublishPhase::Publish);
    assert_eq!(failure.durability(), DurabilityEvidence::FileSynced);
    assert_eq!(fs::read(&dest).unwrap(), b"original");

    // The retained temp must be inspectable and cleanly removable.
    let handle = failure.take_recovery_handle().expect("handle");
    assert_eq!(
        handle.inspect().expect("inspect").temp_state(),
        TempState::Retained
    );
    let temp = handle.info().temp_path().expect("temp path").to_path_buf();
    assert!(temp.exists());
    let receipt = handle.cleanup().expect("cleanup");
    assert_eq!(receipt.temp_state(), TempState::Absent);
    assert!(!temp.exists());
}

#[test]
fn replace_overwrites_existing_destination() {
    let dir = workdir("replace");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("r.bin");
    fs::write(&dest, b"old-content").expect("seed");
    let receipt = staged_at(&dest, b"new-content")
        .seal()
        .publish(opts(PublishMode::Replace, Durability::FileSync))
        .expect("publish");
    assert_eq!(receipt.durability(), DurabilityEvidence::FileSynced);
    assert_eq!(fs::read(&dest).unwrap(), b"new-content");
    assert_eq!(temp_files(&dir), Vec::<PathBuf>::new());
}

#[test]
fn replace_into_directory_is_definite_failure() {
    let dir = workdir("destdir");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("a-directory");
    fs::create_dir(&dest).expect("dest dir");
    let mut failure = staged_at(&dest, b"x")
        .seal()
        .publish(opts(PublishMode::Replace, Durability::BestEffort))
        .expect_err("cannot replace a directory");
    // A directory destination is a *definite* refusal — never
    // indeterminate.
    assert_eq!(failure.effect(), PublishEffect::NotPublished);
    assert_ne!(failure.kind(), PublishFailureKind::DestinationExists);
    assert!(dest.is_dir(), "destination directory untouched");
    let handle = failure.take_recovery_handle().expect("handle");
    handle.cleanup().expect("cleanup");
}

#[test]
fn create_into_missing_parent_is_io_failure() {
    let dir = workdir("noparent");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("no-such-dir").join("f.bin");
    let err = StagedFile::create(&dest).expect_err("missing parent");
    assert_eq!(err.kind(), FileErrorKind::Io);
}

#[test]
fn abort_removes_temp() {
    let dir = workdir("abort");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("ab.bin");
    let staged = staged_at(&dest, b"abort me");
    let temp = staged.temp_path().expect("temp").to_path_buf();
    assert!(temp.exists());
    let receipt = staged.abort().expect("abort");
    assert_eq!(receipt.temp_state(), TempState::Absent);
    assert!(!temp.exists());
    assert!(!dest.exists());
}

#[test]
fn drop_without_publish_removes_temp() {
    let dir = workdir("drop");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("dr.bin");
    let temp = {
        let staged = staged_at(&dest, b"drop me");
        staged.temp_path().expect("temp").to_path_buf()
    };
    assert!(!temp.exists(), "drop best-effort cleanup ran");
    assert!(!dest.exists());
}

#[test]
fn publish_failure_source_is_io_error() {
    let dir = workdir("source");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("s.bin");
    fs::write(&dest, b"keep").expect("seed");
    let mut failure = staged_at(&dest, b"x")
        .seal()
        .publish(opts(PublishMode::CreateNew, Durability::BestEffort))
        .expect_err("refused");
    let source = std::error::Error::source(&failure).expect("source");
    assert!(
        source.downcast_ref::<std::io::Error>().is_some(),
        "failure source must expose the OS io::Error"
    );
    if let Some(h) = failure.take_recovery_handle() {
        let _ = h.cleanup();
    }
}

// ------------------------------------------------------------------
// OS-specific inducible failures
// ------------------------------------------------------------------

/// Windows: an exclusively-open destination cannot be replaced — the
/// OS-level sharing violation is a definite `NotApplied`.
#[cfg(windows)]
#[test]
fn replace_dest_held_exclusively_fails() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = workdir("share");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("held.bin");
    fs::write(&dest, b"keep").expect("seed");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&dest)
        .expect("exclusive open");
    let mut failure = staged_at(&dest, b"new")
        .seal()
        .publish(opts(PublishMode::Replace, Durability::FileSync))
        .expect_err("exclusive dest must refuse");
    assert_eq!(failure.effect(), PublishEffect::NotPublished);
    assert_eq!(failure.kind(), PublishFailureKind::Io);
    assert_eq!(failure.durability(), DurabilityEvidence::FileSynced);
    if let Some(h) = failure.take_recovery_handle() {
        let _ = h.cleanup();
    }
    drop(held);
    assert_eq!(fs::read(&dest).unwrap(), b"keep");
}

/// Unix: a read-only destination directory makes the publish a
/// definite `NotApplied` (EACCES), with the temp retained for
/// recovery. Skipped where the process bypasses permission checks
/// (root) — the probe write detects that and returns early.
#[cfg(unix)]
#[test]
fn replace_in_readonly_dir_is_definite_failure() {
    use std::os::unix::fs::PermissionsExt;
    struct PermGuard(PathBuf);
    impl Drop for PermGuard {
        fn drop(&mut self) {
            let mut p = fs::metadata(&self.0).unwrap().permissions();
            p.set_mode(0o755);
            let _ = fs::set_permissions(&self.0, p);
        }
    }
    let dir = workdir("rodir");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("ro.bin");
    fs::write(&dest, b"keep").expect("seed");
    let staged = staged_at(&dest, b"new");
    let mut perms = fs::metadata(&dir).unwrap().permissions();
    perms.set_mode(0o555);
    fs::set_permissions(&dir, perms).unwrap();
    let pg = PermGuard(dir.clone());
    // Root bypasses directory permissions — verify the restriction
    // actually holds before relying on the failure.
    if fs::write(dir.join(".probe"), b"x").is_ok() {
        let _ = fs::remove_file(dir.join(".probe"));
        return;
    }
    let mut failure = staged
        .seal()
        .publish(opts(PublishMode::Replace, Durability::FileSync))
        .expect_err("readonly dir must refuse");
    assert_eq!(failure.effect(), PublishEffect::NotPublished);
    drop(pg);
    let handle = failure.take_recovery_handle().expect("handle");
    handle.cleanup().expect("cleanup after restore");
    assert_eq!(fs::read(&dest).unwrap(), b"keep");
}

// ------------------------------------------------------------------
// Multi-process CreateNew contention
// ------------------------------------------------------------------

const CHILD_DEST: &str = "RVF_IOFILE_CHILD_DEST";
const CHILD_GATE: &str = "RVF_IOFILE_CHILD_GATE";
const CHILD_PAYLOAD: &str = "RVF_IOFILE_CHILD_PAYLOAD";
const CHILD_EXIT_PUBLISHED: i32 = 0;
const CHILD_EXIT_EXISTS: i32 = 2;
const CHILD_EXIT_OTHER: i32 = 9;

/// Child entry point for [`create_new_contention_multi_process`].
/// Stages + writes before the gate, then publishes once the gate
/// file appears so all processes contend on the same destination.
#[test]
#[ignore = "spawned by create_new_contention_multi_process; not a standalone test"]
fn child_create_new_once() {
    let dest = PathBuf::from(std::env::var(CHILD_DEST).expect("child dest"));
    let gate = PathBuf::from(std::env::var(CHILD_GATE).expect("child gate"));
    let payload: u8 = std::env::var(CHILD_PAYLOAD)
        .expect("child payload")
        .parse()
        .expect("u8");

    let Ok(mut staged) = StagedFile::create(&dest) else {
        std::process::exit(CHILD_EXIT_OTHER)
    };
    if staged.write_all(&[payload; 64]).is_err() {
        std::process::exit(CHILD_EXIT_OTHER);
    }

    let deadline = Instant::now() + Duration::from_secs(60);
    while !gate.exists() {
        if Instant::now() > deadline {
            std::process::exit(CHILD_EXIT_OTHER);
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let result = staged
        .seal()
        .publish(opts(PublishMode::CreateNew, Durability::FileSync));
    match result {
        Ok(_) => std::process::exit(CHILD_EXIT_PUBLISHED),
        Err(mut failure) => {
            if failure.kind() != PublishFailureKind::DestinationExists {
                std::process::exit(CHILD_EXIT_OTHER);
            }
            // Recovery path: inspect + clean our own retained temp.
            if let Some(handle) = failure.take_recovery_handle()
                && handle.cleanup().is_err()
            {
                std::process::exit(CHILD_EXIT_OTHER);
            }
            std::process::exit(CHILD_EXIT_EXISTS);
        }
    }
}

/// AC1: N processes race a single `CreateNew` destination. Exactly
/// one publishes; every loser gets `DestinationExists` +
/// `NotPublished`; the destination is byte-for-byte the winner's.
#[test]
fn create_new_contention_multi_process() {
    const N: u8 = 6;
    let dir = workdir("contention");
    let _g = DirGuard::new(dir.clone());
    let dest = dir.join("contended.bin");
    let gate = dir.join("start.gate");
    let exe = std::env::current_exe().expect("current_exe");

    let mut children: Vec<std::process::Child> = (0..N)
        .map(|i| {
            Command::new(&exe)
                .args([
                    "--exact",
                    "child_create_new_once",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(CHILD_DEST, &dest)
                .env(CHILD_GATE, &gate)
                .env(CHILD_PAYLOAD, i.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn child")
        })
        .collect();

    // Wait until every child has staged its temp, then drop the gate.
    let deadline = Instant::now() + Duration::from_secs(60);
    while temp_files(&dir).len() < N as usize {
        assert!(
            Instant::now() < deadline,
            "children did not stage in time ({}/{} temps)",
            temp_files(&dir).len(),
            N
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    fs::write(&gate, b"go").expect("gate");

    let mut published = 0;
    let mut exists = 0;
    let mut other = 0;
    for child in &mut children {
        match child.wait().expect("wait").code() {
            Some(CHILD_EXIT_PUBLISHED) => published += 1,
            Some(CHILD_EXIT_EXISTS) => exists += 1,
            _ => other += 1,
        }
    }

    assert_eq!(published, 1, "exactly one process may publish");
    assert_eq!(
        exists,
        (N - 1) as usize,
        "all others must see DestinationExists"
    );
    assert_eq!(other, 0, "no other failure class allowed");

    let content = fs::read(&dest).expect("dest");
    assert_eq!(content.len(), 64);
    let winner = content[0];
    assert!(winner < N, "winner payload is one child's byte");
    assert!(content.iter().all(|&b| b == winner));

    assert_eq!(
        temp_files(&dir),
        Vec::<PathBuf>::new(),
        "all temps consumed or cleaned: {:?}",
        temp_files(&dir)
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires O_TMPFILE and linkat(AT_EMPTY_PATH) denied with ENOENT"]
fn denied_descriptor_link_is_refused_before_sync() {
    use ruviform_io_file::PublishParent;
    use std::ffi::OsStr;
    use std::num::NonZeroU64;

    let dir = workdir("held-denied");
    let _guard = DirGuard::new(dir.clone());
    let parent = PublishParent::open_selected(&dir).unwrap();
    let mut staged = parent
        .stage_create_new(OsStr::new("clip.wav"), NonZeroU64::new(4).unwrap())
        .unwrap();
    staged.write_all(b"wave").unwrap();
    let mut failure = staged
        .seal()
        .publish(opts(
            PublishMode::CreateNew,
            Durability::FileAndDirectorySync,
        ))
        .unwrap_err();
    assert_eq!(failure.kind(), PublishFailureKind::Unsupported);
    assert_eq!(failure.phase(), PublishPhase::Validate);
    assert_eq!(failure.effect(), PublishEffect::NotPublished);
    assert_eq!(failure.durability(), DurabilityEvidence::None);
    assert_eq!(failure.info().temp_state(), TempState::Retained);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    failure.take_recovery_handle().unwrap().cleanup().unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

// The named tests do not silently count Unsupported as a successful real
// test on a host without an admitted filesystem and native descriptor link.
#[cfg(target_os = "linux")]
mod held_parent {
    use super::{DirGuard, workdir};
    use ruviform_io_file::rooted::{RelativePath, RootedDir};
    use ruviform_io_file::{
        Durability, DurabilityEvidence, FileErrorKind, PublishEffect, PublishFailure,
        PublishFailureKind, PublishMode, PublishOptions, PublishParent, PublishPhase, SealedFile,
        TempState,
    };
    use std::error::Error as _;
    use std::ffi::OsStr;
    use std::fs;
    use std::io::{self, Read, Seek, SeekFrom, Write};
    use std::num::NonZeroU64;
    use std::sync::Barrier;

    const STRICT: PublishOptions =
        PublishOptions::new(PublishMode::CreateNew, Durability::FileAndDirectorySync);

    fn make_stage(parent: &PublishParent, leaf: &str, data: &[u8]) -> SealedFile {
        let cap = NonZeroU64::new(32).unwrap();
        let mut staged = parent
            .stage_create_new(OsStr::new(leaf), cap)
            .expect("requires an admitted local test filesystem");
        staged.write_all(data).unwrap();
        staged.seal()
    }

    #[test]
    #[ignore = "requires Linux descriptor-link support and an admitted filesystem in TMPDIR"]
    fn held_parent_bounds_readback_strict_publish_and_abort() {
        let dir = workdir("held-bounds");
        let _guard = DirGuard::new(dir.clone());
        let parent = PublishParent::open_selected(&dir).expect("select fixture parent");
        let err = parent
            .stage_create_new(OsStr::new("oversized.wav"), NonZeroU64::MAX)
            .expect_err("logical extent must fit the signed file offset");
        assert_eq!(err.kind(), FileErrorKind::InvalidInput);
        let mut staged = parent
            .stage_create_new(OsStr::new("clip.wav"), NonZeroU64::new(4).unwrap())
            .unwrap();
        assert!(staged.temp_path().is_none());
        assert_eq!(staged.seek(SeekFrom::Start(0)).unwrap(), 0);
        assert_eq!(
            staged.seek(SeekFrom::Start(5)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(staged.stream_position().unwrap(), 0);
        staged.write_all(b"wave").unwrap();
        assert_eq!(
            staged.write(b"+").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

        let mut sealed = staged.seal();
        let mut data = Vec::new();
        sealed
            .open_readback()
            .unwrap()
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data, b"wave");
        let receipt = sealed.publish(STRICT).expect("actual strict publication");
        assert_eq!(
            receipt.durability(),
            DurabilityEvidence::FileAndDirectorySynced
        );
        assert_eq!(receipt.temp_state(), TempState::Absent);
        assert_eq!(fs::read(dir.join("clip.wav")).unwrap(), b"wave");

        make_stage(&parent, "abort.wav", b"abort").abort().unwrap();
        drop(make_stage(&parent, "drop.wav", b"drop"));
        let err = make_stage(&parent, "weak.wav", b"weak")
            .publish(PublishOptions::new(
                PublishMode::CreateNew,
                Durability::FileSync,
            ))
            .unwrap_err();
        assert_eq!(err.kind(), PublishFailureKind::Unsupported);
        assert_eq!(err.phase(), PublishPhase::Validate);
        assert_eq!(err.effect(), PublishEffect::NotPublished);
        drop(err);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "requires Linux descriptor-link support and an admitted filesystem in TMPDIR"]
    fn paired_parent_keeps_read_authority_over_the_published_bytes() {
        const PAYLOAD: &[u8] = b"Ruviform same-parent leaf\0\xff\n";
        let dir = workdir("held-read-publish");
        let _guard = DirGuard::new(dir.clone());
        let (publish, read) = PublishParent::open_selected_with_leaf_read(&dir).unwrap();
        let name = OsStr::new("object.bin");
        let Err(missing) = read.open_regular_leaf(name) else {
            panic!("fixture leaf is not published yet");
        };
        assert_eq!(missing.kind(), FileErrorKind::NotFound);
        fs::create_dir(dir.join("folder")).unwrap();
        let Err(folder) = read.open_regular_leaf(OsStr::new("folder")) else {
            panic!("fixture leaf is a directory");
        };
        assert_eq!(folder.kind(), FileErrorKind::NotRegularFile);
        let mut sealed = make_stage(&publish, "object.bin", PAYLOAD);
        let mut pre_publish = Vec::new();
        sealed
            .open_readback()
            .unwrap()
            .read_to_end(&mut pre_publish)
            .unwrap();
        assert_eq!(pre_publish, PAYLOAD);
        let receipt = sealed.publish(STRICT).unwrap();
        assert_eq!(
            receipt.durability(),
            DurabilityEvidence::FileAndDirectorySynced
        );
        assert_eq!(receipt.temp_state(), TempState::Absent);
        drop(publish);

        let (mut input, byte_len) = read.open_regular_leaf(name).unwrap();
        drop(read);
        assert_eq!(byte_len, 28);
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, PAYLOAD);
        // Independent fixture fingerprint, not a content-addressing claim.
        let fingerprint = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
        assert_eq!(fingerprint, 0xa405_1198_af27_124f);
        assert_eq!(input.seek(SeekFrom::Start(9)).unwrap(), 9);
        let mut suffix = Vec::new();
        input.read_to_end(&mut suffix).unwrap();
        assert_eq!(suffix, &PAYLOAD[9..]);
    }

    #[test]
    #[ignore = "requires Linux openat2, descriptor-link support and an admitted filesystem in TMPDIR"]
    fn approved_nested_child_uses_one_held_object_for_read_and_publish() {
        const BYTES: &[u8] = b"approved child bytes\0\xff";
        let dir = workdir("approved-child");
        let _guard = DirGuard::new(dir.clone());
        let root = dir.join("approved");
        let child = root.join("media/blobs/sha256");
        fs::create_dir_all(&child).unwrap();
        let expected = RootedDir::open(&root).unwrap();
        let relative = RelativePath::new("media/blobs/sha256").unwrap();
        let (publish, read) =
            PublishParent::open_selected_child_with_leaf_read(&root, &expected, &relative).unwrap();
        assert_eq!(fs::read_dir(&child).unwrap().count(), 0);
        let leaf = OsStr::new("clip.bin");

        // Rename an owned fixture directory normally, then make a
        // different directory available under its former spelling.
        let retained = dir.join("retained");
        fs::rename(&child, &retained).unwrap();
        fs::create_dir(&child).unwrap();
        fs::write(child.join(leaf), BYTES).unwrap();
        let Err(error) = read.open_regular_leaf(leaf) else {
            panic!("the replacement directory cannot supply the leaf");
        };
        assert_eq!(error.kind(), FileErrorKind::NotFound);

        let mut sealed = make_stage(&publish, "clip.bin", BYTES);
        let mut staged = Vec::new();
        sealed
            .open_readback()
            .unwrap()
            .read_to_end(&mut staged)
            .unwrap();
        assert_eq!(staged, BYTES);
        assert_eq!(fs::read_dir(&retained).unwrap().count(), 0);
        let receipt = sealed.publish(STRICT).unwrap();
        assert_eq!(
            receipt.durability(),
            DurabilityEvidence::FileAndDirectorySynced
        );
        assert_eq!(receipt.temp_state(), TempState::Absent);
        let collision = make_stage(&publish, "clip.bin", b"different")
            .publish(STRICT)
            .unwrap_err();
        assert_unconfirmed_link(&collision, libc::EEXIST);
        drop(collision);

        let (mut reader, len) = read.open_regular_leaf(leaf).unwrap();
        drop((publish, read));
        let mut published = Vec::new();
        reader.read_to_end(&mut published).unwrap();
        assert_eq!(len, u64::try_from(BYTES.len()).unwrap());
        assert_eq!(published, BYTES);
        assert_eq!(fs::read(retained.join(leaf)).unwrap(), BYTES);
        assert_eq!(fs::read(child.join(leaf)).unwrap(), BYTES);
    }

    #[test]
    #[ignore = "requires Linux openat2 and an admitted filesystem in TMPDIR"]
    fn held_read_parent_checks_the_selected_child_without_opening_a_leaf() {
        let root = workdir("approved-child-identity");
        let _guard = DirGuard::new(root.clone());
        let selected_path = root.join("media/blobs/sha256");
        let other_path = root.join("media/blobs/other");
        fs::create_dir_all(&selected_path).unwrap();
        fs::create_dir(&other_path).unwrap();
        let approved = RootedDir::open(&root).unwrap();
        let selected = RootedDir::open(&selected_path).unwrap();
        let other = RootedDir::open(&other_path).unwrap();
        let child = RelativePath::new("media/blobs/sha256").unwrap();
        let (publish, read) =
            PublishParent::open_selected_child_with_leaf_read(&root, &approved, &child).unwrap();
        drop(publish);

        read.verify_expected_directory(&selected).unwrap();
        assert_eq!(
            read.verify_expected_directory(&other).unwrap_err().kind(),
            FileErrorKind::IdentityMismatch
        );
        assert_eq!(fs::read_dir(&selected_path).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&other_path).unwrap().count(), 0);
    }

    #[test]
    #[ignore = "requires Linux openat2 and an admitted filesystem in TMPDIR"]
    fn approved_child_refuses_wrong_root_and_invalid_existing_components() {
        let dir = workdir("approved-child-refusal");
        let _guard = DirGuard::new(dir.clone());
        let root = dir.join("approved");
        let different = dir.join("different");
        let media = root.join("media");
        let child = media.join("real");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(different.join("media/real")).unwrap();
        fs::write(media.join("ordinary"), b"ordinary").unwrap();
        std::os::unix::fs::symlink("real", media.join("link")).unwrap();
        let expected = RootedDir::open(&root).unwrap();
        let check = |approved: &std::path::Path, child, kind| {
            let child = RelativePath::new(child).unwrap();
            assert_eq!(
                PublishParent::open_selected_child_with_leaf_read(approved, &expected, &child)
                    .unwrap_err()
                    .kind(),
                kind,
                "{child:?}",
            );
        };

        check(&different, "media/real", FileErrorKind::IdentityMismatch);
        check(&root, "", FileErrorKind::InvalidInput);
        for name in ["", "not:portable"] {
            let alternate = RelativePath::from_component(OsStr::new(name)).unwrap();
            assert_eq!(
                PublishParent::open_selected_child_with_leaf_read(&root, &expected, &alternate)
                    .unwrap_err()
                    .kind(),
                FileErrorKind::InvalidInput,
            );
        }
        check(&root, "media/missing", FileErrorKind::NotFound);
        check(&root, "media/ordinary", FileErrorKind::NotDirectory);
        check(&root, "media/ordinary/sub", FileErrorKind::NotDirectory);
        check(&root, "media/link", FileErrorKind::NotDirectory);
        check(&root, "media/link/sub", FileErrorKind::NotDirectory);
        assert_eq!(fs::read_dir(&child).unwrap().count(), 0);
        assert_eq!(
            fs::read_dir(different.join("media/real")).unwrap().count(),
            0
        );
        assert_eq!(fs::read(media.join("ordinary")).unwrap(), b"ordinary");
        assert_eq!(
            fs::read_link(media.join("link")).unwrap(),
            std::path::Path::new("real")
        );
    }

    #[test]
    #[ignore = "requires Linux descriptor-link support and an admitted filesystem in TMPDIR"]
    fn held_parent_follows_the_selected_directory_object() {
        let work = workdir("held-move");
        let _guard = DirGuard::new(work.clone());
        let initial = work.join("selected");
        let moved = work.join("moved");
        fs::create_dir(&initial).unwrap();
        let parent = PublishParent::open_selected(&initial).expect("select fixture parent");

        // A normal move of our test directory must not reselect another directory.
        fs::rename(&initial, &moved).unwrap();
        fs::create_dir(&initial).unwrap();
        fs::write(initial.join("clip.wav"), b"new directory sentinel").unwrap();
        make_stage(&parent, "clip.wav", b"selected directory data")
            .publish(STRICT)
            .expect("publish to the held directory");
        assert_eq!(
            fs::read(moved.join("clip.wav")).unwrap(),
            b"selected directory data"
        );
        let sealed = make_stage(&parent, "clip.wav", b"after removal");
        fs::remove_file(moved.join("clip.wav")).unwrap();
        fs::remove_dir(&moved).unwrap();
        let error = sealed.publish(STRICT).unwrap_err();
        assert_unconfirmed_link(&error, libc::ENOENT);
        assert_eq!(
            fs::read(initial.join("clip.wav")).unwrap(),
            b"new directory sentinel"
        );
    }

    fn assert_unconfirmed_link(error: &PublishFailure, errno: i32) {
        assert_eq!(error.kind(), PublishFailureKind::Io);
        assert_eq!(error.effect(), PublishEffect::Indeterminate);
        assert_eq!(error.phase(), PublishPhase::Publish);
        assert_eq!(error.durability(), DurabilityEvidence::FileSynced);
        assert_eq!(error.info().temp_path(), None);
        assert_eq!(error.info().temp_state(), TempState::Retained);
        assert_eq!(
            error
                .source()
                .and_then(|source| source.downcast_ref::<io::Error>())
                .and_then(io::Error::raw_os_error),
            Some(errno)
        );
    }

    #[test]
    #[ignore = "requires Linux descriptor-link support and an admitted filesystem in TMPDIR"]
    fn held_parent_preserves_sentinel_and_admits_one_contender() {
        let dir = workdir("held-contenders");
        let _guard = DirGuard::new(dir.clone());
        let parent = PublishParent::open_selected(&dir).expect("select fixture parent");
        fs::write(dir.join("existing.wav"), b"existing").unwrap();
        let err = make_stage(&parent, "existing.wav", b"different")
            .publish(STRICT)
            .unwrap_err();
        assert_unconfirmed_link(&err, libc::EEXIST);
        drop(err);
        assert_eq!(fs::read(dir.join("existing.wav")).unwrap(), b"existing");

        let a = make_stage(&parent, "new.wav", b"first");
        let b = make_stage(&parent, "new.wav", b"second");
        let gate = Barrier::new(2);
        let (a, b) = std::thread::scope(|scope| {
            let gate = &gate;
            let a = scope.spawn(move || {
                gate.wait();
                a.publish(STRICT)
            });
            let b = scope.spawn(move || {
                gate.wait();
                b.publish(STRICT)
            });
            (a.join().unwrap(), b.join().unwrap())
        });
        let (winner, loser, expected) = match (a, b) {
            (Ok(winner), Err(loser)) => (winner, loser, &b"first"[..]),
            (Err(loser), Ok(winner)) => (winner, loser, &b"second"[..]),
            other => panic!("expected one publication and one conflict: {other:?}"),
        };
        assert_eq!(
            winner.durability(),
            DurabilityEvidence::FileAndDirectorySynced
        );
        assert_unconfirmed_link(&loser, libc::EEXIST);
        drop(loser);
        assert_eq!(fs::read(dir.join("new.wav")).unwrap(), expected);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }
}

#[test]
fn staged_publish_supports_full_length_destination_components() {
    let dir = workdir("component-length");
    let _g = DirGuard::new(dir.clone());
    // On Windows canonicalize supplies verbatim spelling, isolating
    // component length from the legacy full-path (MAX_PATH) limit.
    let dir = fs::canonicalize(dir).unwrap();
    let names = [230, 231, 240, 255].map(|length| "x".repeat(length));
    for name in names {
        verify_long_destination(&dir, &name);
    }
}

#[cfg(windows)]
#[test]
fn staged_publish_measures_utf16_units_not_unicode_scalars() {
    let dir = workdir("component-utf16");
    let _g = DirGuard::new(dir.clone());
    let dir = fs::canonicalize(dir).unwrap();
    let name = format!("{}x", "\u{1f600}".repeat(127));
    assert_eq!(name.encode_utf16().count(), 255);
    verify_long_destination(&dir, &name);
}

fn verify_long_destination(dir: &Path, name: &str) {
    let dest = dir.join(name);
    // Independent raw filesystem oracle: the actual destination is
    // valid before exercising the staged-file implementation.
    fs::write(&dest, b"raw").expect("valid destination name");
    assert_eq!(fs::read(&dest).unwrap(), b"raw");
    fs::remove_file(&dest).unwrap();

    let first = staged_at(&dest, b"new");
    let second = staged_at(&dest, b"replacement");
    let first_temp = first.temp_path().unwrap().to_path_buf();
    let second_temp = second.temp_path().unwrap().to_path_buf();
    assert_ne!(first_temp, second_temp);
    assert_eq!(first_temp.parent().unwrap(), dir);
    assert_eq!(second_temp.parent().unwrap(), dir);
    assert!(!dest.exists(), "staging must not create the destination");
    let receipt = first
        .seal()
        .publish(opts(PublishMode::CreateNew, Durability::FileSync))
        .expect("long-name create-new publish");
    assert_eq!(receipt.temp_state(), TempState::Absent);
    assert_eq!(fs::read(&dest).unwrap(), b"new");
    let mut failure = second
        .seal()
        .publish(opts(PublishMode::CreateNew, Durability::FileSync))
        .expect_err("create-new must refuse the existing destination");
    assert_eq!(failure.kind(), PublishFailureKind::DestinationExists);
    assert_eq!(failure.effect(), PublishEffect::NotPublished);
    assert_eq!(fs::read(&dest).unwrap(), b"new");
    failure.take_recovery_handle().unwrap().cleanup().unwrap();
    assert!(!first_temp.exists());
    assert!(!second_temp.exists());

    let receipt = staged_at(&dest, b"replacement")
        .seal()
        .publish(opts(PublishMode::Replace, Durability::FileSync))
        .expect("long-name replacement");
    assert_eq!(receipt.temp_state(), TempState::Absent);
    assert_eq!(fs::read(&dest).unwrap(), b"replacement");
    fs::remove_file(&dest).unwrap();
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0, "no staging residue");
}

// Native Windows held-parent, explicit file-sync contract. These require
// local NTFS and real link/disposition/reparse semantics, not a mock or
// silent fallback. Hosted Windows executes the entire ignored group.
#[cfg(windows)]
mod file_sync_parent {
    use super::{DirGuard, workdir};
    use ruviform_io_file::rooted::{RelativePath, RootedDir};
    use ruviform_io_file::{
        Durability, DurabilityEvidence, FileErrorKind, FileSyncPublishParent, PublishEffect,
        PublishFailure, PublishFailureKind, PublishMode, PublishOptions, PublishParent,
        PublishPhase, ReadLeafParent, SealedFile, TempState, VisibilityRequirement,
    };
    use std::ffi::OsStr;
    use std::fs;
    use std::io::{self, Read, Seek, SeekFrom, Write};
    use std::num::NonZeroU64;
    use std::path::Path;
    use std::sync::Barrier;

    const OPTIONS: PublishOptions =
        PublishOptions::new(PublishMode::CreateNew, Durability::FileSync);

    fn parent(dir: &Path) -> (FileSyncPublishParent, ReadLeafParent) {
        FileSyncPublishParent::open_selected_with_leaf_read(dir)
            .expect("test requires local NTFS and actual native primitives")
    }

    fn stage(parent: &FileSyncPublishParent, leaf: &str, bytes: &[u8]) -> SealedFile {
        let mut staged = parent
            .stage_create_new(OsStr::new(leaf), NonZeroU64::new(32).unwrap())
            .expect("stage");
        staged.write_all(bytes).unwrap();
        staged.seal()
    }

    fn readback(read: &ReadLeafParent, leaf: &str, expected: &[u8]) {
        let (mut reader, len) = read.open_regular_leaf(OsStr::new(leaf)).unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(len, u64::try_from(expected.len()).unwrap());
        assert_eq!(bytes, expected);
    }

    fn assert_collision(mut error: PublishFailure) {
        assert_eq!(error.effect(), PublishEffect::Indeterminate);
        assert_eq!(error.phase(), PublishPhase::Publish);
        assert_eq!(error.durability(), DurabilityEvidence::FileSynced);
        assert_eq!(error.info().temp_state(), TempState::Retained);
        let recovered = error.take_recovery_handle().unwrap();
        assert_eq!(
            recovered.inspect().unwrap().temp_state(),
            TempState::Retained
        );
        assert_eq!(recovered.cleanup().unwrap().temp_state(), TempState::Absent);
    }

    fn junction(target: &Path, link: &Path) {
        // Directory junctions do not depend on developer-mode or the
        // CreateSymbolicLink privilege. The test does not skip on failure.
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(output.status.success(), "mklink /J: {output:?}");
    }

    #[test]
    #[ignore = "requires local NTFS and native Windows file-link/disposition primitives"]
    fn bounds_readbacks_and_file_sync_receipt() {
        const PAYLOAD: &[u8] = b"Ruviform same-parent leaf\0\xff\n";
        let dir = workdir("ntfs-bounds");
        let _guard = DirGuard::new(dir.clone());
        assert_eq!(
            PublishParent::open_selected(&dir).unwrap_err().kind(),
            FileErrorKind::Unsupported
        );
        let (parent, read) = parent(&dir);
        assert_eq!(
            parent
                .stage_create_new(OsStr::new("clip"), NonZeroU64::MAX)
                .unwrap_err()
                .kind(),
            FileErrorKind::InvalidInput
        );
        for leaf in ["", ".", "..", "a/b", "a\\b", "a:b", "CON", "a.", "a "] {
            assert_eq!(
                parent
                    .stage_create_new(OsStr::new(leaf), NonZeroU64::new(32).unwrap())
                    .unwrap_err()
                    .kind(),
                FileErrorKind::InvalidInput
            );
            let Err(error) = read.open_regular_leaf(OsStr::new(leaf)) else {
                panic!("bad leaf accepted: {leaf}")
            };
            assert_eq!(error.kind(), FileErrorKind::InvalidInput);
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let mut staged = parent
            .stage_create_new(OsStr::new("object.bin"), NonZeroU64::new(28).unwrap())
            .unwrap();
        let temp = staged.temp_path().unwrap().to_path_buf();
        assert!(temp.exists());
        assert!(!dir.join("object.bin").exists());
        assert_eq!(
            staged.seek(SeekFrom::Start(29)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(staged.stream_position().unwrap(), 0);
        staged.write_all(PAYLOAD).unwrap();
        assert_eq!(
            staged.write(b"!").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(
            fs::read(&temp).is_err(),
            "exclusive stage not exposed for reading"
        );
        let mut sealed = staged.seal();
        let mut before = Vec::new();
        sealed
            .open_readback()
            .unwrap()
            .read_to_end(&mut before)
            .unwrap();
        assert_eq!(before, PAYLOAD);
        let receipt = sealed.publish(OPTIONS).unwrap();
        assert_eq!(receipt.durability(), DurabilityEvidence::FileSynced);
        assert_eq!(receipt.temp_state(), TempState::Absent);
        assert!(!temp.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let (mut reader, len) = read.open_regular_leaf(OsStr::new("object.bin")).unwrap();
        drop((parent, read));
        let mut after = Vec::new();
        reader.read_to_end(&mut after).unwrap();
        assert_eq!(len, 28);
        assert_eq!(after, PAYLOAD);
        let fingerprint = after.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
        assert_eq!(fingerprint, 0xa405_1198_af27_124f);
        assert_eq!(fs::read(dir.join("object.bin")).unwrap(), PAYLOAD);
    }

    #[test]
    #[ignore = "requires local NTFS and native Windows file-link/disposition primitives"]
    fn collision_preserves_existing_and_single_atomic_contender_wins() {
        let dir = workdir("ntfs-collision");
        let _guard = DirGuard::new(dir.clone());
        let (parent, read) = parent(&dir);
        fs::write(dir.join("existing.bin"), b"sentinel").unwrap();
        assert_collision(
            stage(&parent, "existing.bin", b"replacement")
                .publish(OPTIONS)
                .unwrap_err(),
        );
        readback(&read, "existing.bin", b"sentinel");
        fs::create_dir(dir.join("folder")).unwrap();
        assert_collision(
            stage(&parent, "folder", b"wrong")
                .publish(OPTIONS)
                .unwrap_err(),
        );
        assert!(dir.join("folder").is_dir());
        let a = stage(&parent, "race.bin", b"first");
        let b = stage(&parent, "race.bin", b"second");
        let barrier = Barrier::new(2);
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| {
                barrier.wait();
                a.publish(OPTIONS)
            });
            let b = scope.spawn(|| {
                barrier.wait();
                b.publish(OPTIONS)
            });
            (a.join().unwrap(), b.join().unwrap())
        });
        let (winner, loser, bytes) = match (a, b) {
            (Ok(winner), Err(loser)) => (winner, loser, &b"first"[..]),
            (Err(loser), Ok(winner)) => (winner, loser, &b"second"[..]),
            other => panic!("exactly one native publication must succeed: {other:?}"),
        };
        assert_eq!(winner.durability(), DurabilityEvidence::FileSynced);
        assert_eq!(winner.temp_state(), TempState::Absent);
        assert_collision(loser);
        readback(&read, "race.bin", bytes);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    }

    #[test]
    #[ignore = "requires local NTFS and native Windows file-link/disposition primitives"]
    fn held_parent_survives_approved_spelling_swap_without_cleanup_redirection() {
        let dir = workdir("ntfs-junction-swap");
        let _guard = DirGuard::new(dir.clone());
        let selected = dir.join("selected");
        let other = dir.join("other");
        let alias = dir.join("alias");
        fs::create_dir(&selected).unwrap();
        fs::create_dir(&other).unwrap();
        junction(&selected, &alias);
        let expected = RootedDir::open(&selected).unwrap();
        let (parent, read) = parent(&alias);
        read.verify_expected_directory(&expected).unwrap();
        let staged = stage(&parent, "out.bin", b"selected");
        let source_temp = staged
            .temp_path()
            .unwrap()
            .file_name()
            .unwrap()
            .to_os_string();
        // The held directory is the junction's initially selected target,
        // not the junction's mutable spelling. Replace only our link.
        fs::remove_dir(&alias).unwrap();
        junction(&other, &alias);
        fs::write(other.join(&source_temp), b"foreign stage").unwrap();
        fs::write(other.join("out.bin"), b"other").unwrap();
        let other_root = RootedDir::open(&other).unwrap();
        assert_eq!(
            read.verify_expected_directory(&other_root)
                .unwrap_err()
                .kind(),
            FileErrorKind::IdentityMismatch
        );
        let Err(error) = read.open_regular_leaf(OsStr::new("out.bin")) else {
            panic!("new alias target must not supply a leaf");
        };
        assert_eq!(error.kind(), FileErrorKind::NotFound);
        assert_eq!(
            staged.publish(OPTIONS).unwrap().temp_state(),
            TempState::Absent
        );
        assert!(!selected.join(&source_temp).exists());
        readback(&read, "out.bin", b"selected");
        assert_eq!(fs::read(selected.join("out.bin")).unwrap(), b"selected");
        assert_eq!(fs::read(other.join("out.bin")).unwrap(), b"other");
        assert_eq!(
            fs::read(other.join(&source_temp)).unwrap(),
            b"foreign stage"
        );
        fs::remove_dir(&alias).unwrap();
    }

    #[test]
    #[ignore = "requires local NTFS and native Windows file-link/disposition primitives"]
    fn nested_approved_parent_identity_rename_and_reparse_refusal() {
        let dir = workdir("ntfs-child");
        let _guard = DirGuard::new(dir.clone());
        let root = dir.join("approved");
        let child = root.join("media/objects");
        let other = dir.join("other");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(other.join("media/objects")).unwrap();
        fs::write(root.join("ordinary"), b"ordinary").unwrap();
        let reparse = root.join("linked");
        junction(&other, &reparse);
        let expected = RootedDir::open(&root).unwrap();
        for invalid in [
            "",
            "linked",
            "linked/media",
            "ordinary",
            "ordinary/child",
            "missing",
        ] {
            let rel = RelativePath::new(invalid).unwrap();
            assert!(
                FileSyncPublishParent::open_selected_child_with_leaf_read(&root, &expected, &rel)
                    .is_err(),
                "{invalid}"
            );
        }
        let rel = RelativePath::new("media/objects").unwrap();
        assert_eq!(
            FileSyncPublishParent::open_selected_child_with_leaf_read(&other, &expected, &rel)
                .unwrap_err()
                .kind(),
            FileErrorKind::IdentityMismatch
        );
        let (parent, read) =
            FileSyncPublishParent::open_selected_child_with_leaf_read(&root, &expected, &rel)
                .unwrap();
        let moved = root.join("retained");
        let held = match fs::rename(&child, &moved) {
            Ok(()) => {
                fs::create_dir(&child).unwrap();
                fs::write(child.join("clip.bin"), b"replacement").unwrap();
                moved.clone()
            }
            Err(error) => {
                // Windows may deny a directory rename when a handle is
                // open. Only expected share/access refusal is accepted;
                // the separate junction swap test always replaces the
                // original spelling successfully.
                assert!(matches!(error.raw_os_error(), Some(5 | 32)), "{error}");
                assert!(child.is_dir());
                assert!(!moved.exists());
                child.clone()
            }
        };
        assert_eq!(
            stage(&parent, "clip.bin", b"retained")
                .publish(OPTIONS)
                .unwrap()
                .temp_state(),
            TempState::Absent
        );
        readback(&read, "clip.bin", b"retained");
        assert_eq!(fs::read(held.join("clip.bin")).unwrap(), b"retained");
        if held == moved {
            assert_eq!(fs::read(child.join("clip.bin")).unwrap(), b"replacement");
        }
        assert_eq!(
            fs::read_dir(other.join("media/objects")).unwrap().count(),
            0
        );
        let leaf_junction = held.join("foreign");
        junction(&other, &leaf_junction);
        let Err(error) = read.open_regular_leaf(OsStr::new("foreign")) else {
            panic!("read followed reparse leaf")
        };
        assert_eq!(error.kind(), FileErrorKind::NotRegularFile);
        assert_collision(
            stage(&parent, "foreign", b"wrong")
                .publish(OPTIONS)
                .unwrap_err(),
        );
        assert!(leaf_junction.is_dir());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        fs::remove_dir(&leaf_junction).unwrap();
        fs::remove_dir(&reparse).unwrap();
    }

    #[test]
    #[ignore = "requires local NTFS and native Windows file-link/disposition primitives"]
    fn file_symlink_neither_followed_nor_replaced() {
        let dir = workdir("ntfs-symlink");
        let _guard = DirGuard::new(dir.clone());
        let (parent, read) = parent(&dir);
        fs::write(dir.join("target.bin"), b"target").unwrap();
        let link = dir.join("link.bin");
        std::os::windows::fs::symlink_file(dir.join("target.bin"), &link)
            .expect("Windows native fixture must support file symbolic links");
        let Err(error) = read.open_regular_leaf(OsStr::new("link.bin")) else {
            panic!("read followed symlink")
        };
        assert_eq!(error.kind(), FileErrorKind::NotRegularFile);
        assert_collision(
            stage(&parent, "link.bin", b"replacement")
                .publish(OPTIONS)
                .unwrap_err(),
        );
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(dir.join("target.bin")).unwrap(), b"target");
        assert_eq!(fs::read(&link).unwrap(), b"target");
    }

    #[test]
    #[ignore = "requires local NTFS and native Windows file-link/disposition primitives"]
    fn cancellation_validation_and_recovery_do_not_unlink_destination() {
        let dir = workdir("ntfs-recovery");
        let _guard = DirGuard::new(dir.clone());
        let (parent, read) = parent(&dir);
        let staged = stage(&parent, "abort.bin", b"abort");
        let temp = staged.temp_path().unwrap().to_path_buf();
        assert!(fs::rename(&temp, dir.join("attacker")).is_err());
        assert!(fs::write(&temp, b"attacker").is_err());
        assert_eq!(staged.abort().unwrap().temp_state(), TempState::Absent);
        assert!(!temp.exists());
        assert!(!dir.join("abort.bin").exists());
        let staged = stage(&parent, "drop.bin", b"drop");
        let temp = staged.temp_path().unwrap().to_path_buf();
        drop(staged);
        assert!(!temp.exists());
        for options in [
            PublishOptions::new(PublishMode::CreateNew, Durability::FileAndDirectorySync),
            PublishOptions::new(PublishMode::CreateNew, Durability::BestEffort),
            PublishOptions::new(PublishMode::Replace, Durability::FileSync),
            OPTIONS.with_visibility(VisibilityRequirement::BestEffort),
        ] {
            let mut error = stage(&parent, "invalid.bin", b"invalid")
                .publish(options)
                .unwrap_err();
            assert_eq!(error.kind(), PublishFailureKind::Unsupported);
            assert_eq!(error.phase(), PublishPhase::Validate);
            assert_eq!(error.effect(), PublishEffect::NotPublished);
            assert_eq!(error.durability(), DurabilityEvidence::None);
            assert_eq!(
                error
                    .take_recovery_handle()
                    .unwrap()
                    .cleanup()
                    .unwrap()
                    .temp_state(),
                TempState::Absent
            );
            assert!(!dir.join("invalid.bin").exists());
        }
        fs::write(dir.join("keep.bin"), b"original").unwrap();
        let error = stage(&parent, "keep.bin", b"staged")
            .publish(OPTIONS)
            .unwrap_err();
        assert_eq!(error.effect(), PublishEffect::Indeterminate);
        let temp = error.info().temp_path().unwrap().to_path_buf();
        drop(error); // named recovery drop does not unlink
        assert_eq!(fs::read(&temp).unwrap(), b"staged");
        readback(&read, "keep.bin", b"original");
        fs::remove_file(temp).unwrap(); // known fixture owned cleanup
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
