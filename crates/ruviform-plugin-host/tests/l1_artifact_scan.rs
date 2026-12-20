//! Owned protocol fixture tests. Native ABI evidence is in the adapter fixture suites.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ruviform_plugin_core::scan_artifact::{measure_scan_bytes, open_scan_file};
use ruviform_plugin_core::{AdapterIdentity, ArtifactSha256, L1ArtifactLaunch};
use ruviform_plugin_host::{ArtifactScanError, ArtifactScanReport, scan_artifact_once};

static NEXT: AtomicU64 = AtomicU64::new(0);
const WAIT: Duration = Duration::from_secs(15);

struct Fixtures(PathBuf);

impl Fixtures {
    fn new() -> Self {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = ruviform_test_support::test_tmp_dir()
            .join(format!("rf1725-owned-{}-{serial}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn launch(&self, mode: &str) -> L1ArtifactLaunch {
        let file = self.0.join(format!("{mode}.fixture"));
        std::fs::write(&file, mode).unwrap();
        L1ArtifactLaunch::measure(file, AdapterIdentity::new("vst3").unwrap()).unwrap()
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn worker() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_l1-test-worker"))
        .canonicalize()
        .unwrap()
}

fn build_hash() -> ArtifactSha256 {
    measure_scan_bytes(open_scan_file(&worker()).unwrap()).unwrap()
}

fn scan(
    launch: &L1ArtifactLaunch,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<ArtifactScanReport, ArtifactScanError> {
    let hash = build_hash();
    scan_artifact_once(&worker(), &hash, launch, Instant::now() + timeout, cancel)
}

fn assert_reaped(launch: &L1ArtifactLaunch, stage: &str) {
    let contents =
        std::fs::read_to_string(launch.artifact_path().with_extension("receipt")).unwrap();
    let (pid, observed) = contents.split_once(' ').unwrap();
    assert_eq!(observed, stage);
    assert!(pid.parse::<u32>().unwrap() > 0);
    #[cfg(target_os = "linux")]
    assert!(
        !Path::new("/proc").join(pid).exists(),
        "direct fixture child remains"
    );
}

#[test]
fn only_correlated_bounded_metadata_and_clean_exit_are_accepted() {
    let cases = Fixtures::new();
    let valid = cases.launch("pass");
    let cancel = AtomicBool::new(false);
    let report = scan(&valid, WAIT, &cancel).unwrap();
    assert_eq!(report.descriptors.len(), 1);
    assert_eq!(report.descriptors[0].id, "owned-test-class");
    assert_eq!(&report.artifact_sha256, valid.artifact_sha256());
    assert_reaped(&valid, "scanned");

    for (mode, stage) in [
        ("wrong-seq", "scanned"),
        ("wrong-version", "started"),
        ("oversized", "scanned"),
        ("empty", "scanned"),
        ("duplicate", "scanned"),
        ("extra", "scanned"),
    ] {
        let launch = cases.launch(mode);
        assert_eq!(
            scan(&launch, WAIT, &cancel),
            Err(ArtifactScanError::InvalidReply)
        );
        assert_reaped(&launch, stage);
    }
    let crash = cases.launch("exit-99");
    assert_eq!(
        scan(&crash, WAIT, &cancel),
        Err(ArtifactScanError::Crashed(Some(99)))
    );
    assert_reaped(&crash, "started");
}

#[test]
fn missing_runner_bad_identities_and_prestart_stop_never_spawn() {
    let cases = Fixtures::new();
    let launch = cases.launch("pass");
    let hash = build_hash();
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + WAIT;
    let bad = ArtifactSha256::new("0".repeat(64)).unwrap();
    assert_eq!(
        scan_artifact_once(&cases.0.join("absent"), &hash, &launch, deadline, &cancel),
        Err(ArtifactScanError::Unavailable)
    );
    assert_eq!(
        scan_artifact_once(&worker(), &bad, &launch, deadline, &cancel),
        Err(ArtifactScanError::RunnerMismatch)
    );
    let wrong = L1ArtifactLaunch::new(
        launch.artifact_path(),
        bad,
        launch.adapter_identity().clone(),
    );
    assert_eq!(
        scan_artifact_once(&worker(), &hash, &wrong, deadline, &cancel),
        Err(ArtifactScanError::ArtifactMismatch)
    );
    assert_eq!(
        scan_artifact_once(&worker(), &hash, &launch, Instant::now(), &cancel),
        Err(ArtifactScanError::TimedOut)
    );
    cancel.store(true, Ordering::Release);
    assert_eq!(
        scan_artifact_once(&worker(), &hash, &launch, deadline, &cancel),
        Err(ArtifactScanError::Cancelled)
    );
    assert!(!launch.artifact_path().with_extension("receipt").exists());
}

#[test]
fn all_stalled_phases_use_one_deadline_and_reap() {
    let cases = Fixtures::new();
    let cancel = AtomicBool::new(false);
    for (mode, stage) in [
        ("pre-hello", "started"),
        ("post-scan", "scanned"),
        ("post-reply", "scanned"),
    ] {
        let launch = cases.launch(mode);
        assert_eq!(
            scan(&launch, Duration::from_secs(3), &cancel),
            Err(ArtifactScanError::TimedOut)
        );
        assert_reaped(&launch, stage);
    }
}

#[test]
fn cancellation_after_scan_receipt_reaps_without_publishing() {
    let cases = Fixtures::new();
    let launch = cases.launch("post-scan");
    let receipt = launch.artifact_path().with_extension("receipt");
    let cancel = AtomicBool::new(false);
    let hash = build_hash();
    let result = std::thread::scope(|scope| {
        let deadline = Instant::now() + WAIT;
        let (notice, token) = (&receipt, &cancel);
        scope.spawn(move || {
            while Instant::now() < deadline {
                if std::fs::read_to_string(notice).is_ok_and(|value| value.ends_with(" scanned")) {
                    token.store(true, Ordering::Release);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("owned fixture did not receive Scan");
        });
        scan_artifact_once(&worker(), &hash, &launch, deadline, &cancel)
    });
    assert_eq!(result, Err(ArtifactScanError::Cancelled));
    assert_reaped(&launch, "scanned");
}
