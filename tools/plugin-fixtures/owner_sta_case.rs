//! Included by the real ABI L1 test suites. The harness re-execs itself so
//! test-only env is inherited only by this test and its own runner children.
use super::{
    assert_fixture_present, drive_to_processing, instantiate, owner_test_descriptor, runner_program,
};
use ruviform_plugin_core::{GuiSize, HostError, ParentLease};
use ruviform_plugin_host::{HostCommand, HostReply, OutOfProcessSpec, PluginHost};
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const IS_CLAP: bool = super::OWNER_TEST_IS_CLAP;

#[derive(Debug)]
struct Observation<'a> {
    pid: u32,
    tid: u32,
    phase: &'a str,
    hr: i32,
    apartment: i32,
    object: bool,
}

fn parse(row: &str) -> Observation<'_> {
    let cols: Vec<_> = row.split_whitespace().collect();
    assert_eq!(cols.len(), 6, "partial fixture record: {row:?}");
    Observation {
        pid: cols[0].parse().unwrap(),
        tid: cols[1].parse().unwrap(),
        phase: cols[2],
        hr: cols[3].parse().unwrap(),
        apartment: cols[4].parse().unwrap(),
        object: cols[5].parse().unwrap(),
    }
}

fn accepts(owner: (u32, u32), row: &Observation<'_>) -> bool {
    // Native OS observations, independent of the runner's startup return.
    (row.pid, row.tid) == owner && row.hr >= 0 && matches!(row.apartment, 0 | 3) && row.object
}

fn check_trace(data: &str, rejection: bool) {
    let rows: Vec<_> = data.lines().map(parse).collect();
    let init = if IS_CLAP {
        "clap.init"
    } else {
        "vst.component-init"
    };
    let live = rows
        .iter()
        .find(|r| r.phase == init)
        .expect("no plugin init callback");
    let owner = (live.pid, live.tid);
    assert_ne!(live.pid, std::process::id(), "fixture not in an L1 child");
    let control = rows
        .iter()
        .find(|r| r.phase == "wrong-thread")
        .expect("no negative control");
    assert_eq!(control.pid, live.pid);
    assert_ne!(control.tid, live.tid);
    assert!(!accepts(owner, control), "wrong-thread call admitted");
    for row in rows.iter().filter(|r| r.phase != "wrong-thread") {
        assert!(
            accepts(owner, row),
            "{row:?} violates STA, COM object or owner identity"
        );
    }
    let count = |stage| rows.iter().filter(|r| r.phase == stage).count();
    if rejection {
        assert_eq!(count(init), 1);
        assert_eq!(
            count(if IS_CLAP {
                "clap.gui-create"
            } else {
                "vst.create-view"
            }),
            0
        );
        return;
    }
    let (once, twice): (&[&str], &[&str]) = if IS_CLAP {
        (
            &["clap.init", "clap.destroy", "clap.callback"],
            &[
                "clap.gui-create",
                "clap.gui-parent",
                "clap.gui-destroy",
                "clap.state",
            ],
        )
    } else {
        (
            &[
                "vst.component-init",
                "vst.component-terminate",
                "vst.component-release",
                "vst.controller-init",
                "vst.controller-terminate",
                "vst.controller-release",
            ],
            &[
                "vst.create-view",
                "vst.attached",
                "vst.removed",
                "vst.state",
            ],
        )
    };
    for &stage in once {
        assert!(
            count(stage) >= 2,
            "missing both instance lifetimes at {stage}: {data}"
        );
    }
    for &stage in twice {
        assert!(
            count(stage) >= 4,
            "missing both reopen cycles at {stage}: {data}"
        );
    }
}

fn exercise(path: &Path, rejection: bool) {
    let descriptor = owner_test_descriptor();
    let mut host = PluginHost::new();
    // Same bundled child, two independently minted instances. The factory
    // registry and pre-Initialize descriptor probe are not editor callbacks.
    host.register_out_of_process(OutOfProcessSpec::new(descriptor, runner_program()))
        .unwrap();
    let a = instantiate(&mut host, descriptor.id);
    let b = if rejection {
        None
    } else {
        Some(instantiate(&mut host, descriptor.id))
    };
    drop(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap(),
    );
    if let Some(second) = b {
        for handle in [a, second] {
            drive_to_processing(&mut host, handle);
            for _ in 0..2 {
                assert!(matches!(
                    host.execute(HostCommand::OpenGui {
                        handle,
                        parent: ParentLease::new(1, 0),
                        size: GuiSize {
                            width: 480.0,
                            height: 320.0
                        },
                    }),
                    Ok(HostReply::Opened { .. })
                ));
                assert!(matches!(
                    host.execute(HostCommand::SaveState { handle }),
                    Ok(HostReply::State { .. })
                ));
                assert_eq!(
                    host.execute(HostCommand::CloseGui { handle }),
                    Ok(HostReply::Ok)
                );
            }
        }
        if IS_CLAP {
            let until = Instant::now() + Duration::from_secs(5);
            while fs::read_to_string(path)
                .unwrap()
                .lines()
                .filter(|s| s.contains(" clap.callback "))
                .count()
                < 2
            {
                assert!(
                    Instant::now() < until,
                    "two CLAP main-thread callbacks not observed"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        for handle in [a, second] {
            host.execute(HostCommand::StopProcessing { handle })
                .unwrap();
            host.execute(HostCommand::Deactivate { handle }).unwrap();
            host.execute(HostCommand::Destroy { handle }).unwrap();
        }
    } else {
        assert_eq!(
            host.execute(HostCommand::Initialize { handle: a }),
            Err(HostError::PluginFailed)
        );
        host.execute(HostCommand::Destroy { handle: a }).unwrap();
    }
    drop(host);
    check_trace(&fs::read_to_string(path).unwrap(), rejection);
}

#[test]
#[ignore = "requires real Windows GUI session and separately built L1 fixture/runner"]
fn owner_sta_real_abi() {
    assert_fixture_present();
    if let Some(path) = std::env::var_os("RUVIFORM_TEST_OWNER_SCOPE") {
        exercise(
            Path::new(&path),
            std::env::var_os("RUVIFORM_TEST_OWNER_STA_REJECT_INIT").is_some(),
        );
        return;
    }
    for rejection in [false, true] {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = ruviform_test_support::test_tmp_dir()
            .join(format!("ruviform-owner-sta-{}-{n}.log", std::process::id()));
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "owner_sta_case::owner_sta_real_abi",
                "--ignored",
                "--nocapture",
            ])
            .env("RUVIFORM_TEST_OWNER_SCOPE", &path)
            .env("RUVIFORM_TEST_OWNER_STA_LOG", &path);
        if rejection {
            child.env("RUVIFORM_TEST_OWNER_STA_REJECT_INIT", "1");
        } else {
            child.env_remove("RUVIFORM_TEST_OWNER_STA_REJECT_INIT");
        }
        let status = child.status().unwrap();
        assert!(
            status.success(),
            "subtest failed; native observations: {}",
            path.display()
        );
        // A test executable that matches zero cases exits zero, but cannot have written this log.
        check_trace(&fs::read_to_string(&path).unwrap(), rejection);
        fs::remove_file(path).unwrap();
    }
}
