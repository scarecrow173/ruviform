use ruviform_exec::{CancellationToken, OfflineConfig, OfflineDriver, OfflineError, Progress};
use ruviform_rt::{Processor, RtContext, RtProcessor};
use std::{
    convert::Infallible,
    sync::{Arc, Barrier, mpsc},
    time::Duration,
};

#[derive(Clone)]
struct Stage {
    prepare_gate: Option<Arc<Barrier>>,
    panic_process: bool,
}
struct Kernel(bool);
impl Processor for Stage {
    type Setup = ();
    type Rt = Kernel;
    type Error = Infallible;
    fn prepare(&mut self, (): ()) -> Result<Self::Rt, Self::Error> {
        if let Some(gate) = &self.prepare_gate {
            gate.wait();
            panic!("prepare panicked in owned test stage");
        }
        Ok(Kernel(self.panic_process))
    }
}
impl RtProcessor for Kernel {
    type Io = usize;
    fn process(&mut self, _: &mut Self::Io, _: &RtContext) {
        assert!(!self.0, "process panicked in owned test kernel");
    }
}

#[test]
fn offline_fault_all_prepares_panicking_releases_producer() {
    let (tx, rx) = mpsc::channel();
    let run = std::thread::spawn(move || {
        let result = OfflineDriver::run_parallel(
            OfflineConfig {
                workers: 2,
                queue_capacity: 1,
            },
            &Stage {
                prepare_gate: Some(Arc::new(Barrier::new(2))),
                panic_process: false,
            },
            (),
            (0..128).collect(),
            &CancellationToken::new(),
            &Progress::new(),
        );
        tx.send(result).unwrap();
    });
    let result = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("bounded producer did not exit");
    run.join().unwrap();
    assert!(
        matches!(result, Err(OfflineError::WorkerPanicked)),
        "{result:?}"
    );
}

#[test]
fn offline_fault_single_parallel_worker_panics_are_typed() {
    for prepare_gate in [None, Some(Arc::new(Barrier::new(1)))] {
        let result = OfflineDriver::run_parallel(
            OfflineConfig {
                workers: 1,
                queue_capacity: 1,
            },
            &Stage {
                prepare_gate,
                panic_process: true,
            },
            (),
            vec![0],
            &CancellationToken::new(),
            &Progress::new(),
        );
        assert!(
            matches!(result, Err(OfflineError::WorkerPanicked)),
            "{result:?}"
        );
    }
}

#[test]
fn offline_fault_all_listeners_panicking_releases_producer() {
    let (tx, rx) = mpsc::channel();
    let run = std::thread::spawn(move || {
        let mut progress = Progress::new();
        progress.set_listener(|completed, _| {
            // The initial reset succeeds. Each worker exits unexpectedly
            // the first time it reports a completed chunk.
            assert_eq!(completed, 0, "progress listener panicked");
        });
        let result = OfflineDriver::run_parallel(
            OfflineConfig {
                workers: 2,
                queue_capacity: 1,
            },
            &Stage {
                prepare_gate: None,
                panic_process: false,
            },
            (),
            (0..128).collect(),
            &CancellationToken::new(),
            &progress,
        );
        tx.send(result).unwrap();
    });
    let result = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("producer retained after the last worker exited");
    run.join().unwrap();
    assert!(
        matches!(result, Err(OfflineError::WorkerPanicked)),
        "{result:?}"
    );
}
