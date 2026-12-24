//! Linux's fixed logical control/main thread (no GUI or platform run loop).
//!
//! Dormant, Send control faces move here once; the non-Send audio faces
//! remain on the command thread. All ABI lifecycle/control/service/drop
//! work runs on the same owner. The command loop never borrows the owner
//! registry, waits on a hook, or locks it during `BlockIn`.

use std::collections::{HashMap, hash_map::Entry};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::thread;

use ruviform_plugin_core::{ErasedControlPlugin, HostError};

use super::{ControlResult, LoopMsg, OwnerRequest, guarded, run_control_on_face, run_service};

type Face = Box<dyn ErasedControlPlugin>;

enum Job {
    Install {
        instance: u32,
        face: Face,
    },
    Request {
        instance: u32,
        request: OwnerRequest,
        reply_id: u64,
    },
    Retire {
        instance: u32,
        needs_deactivate: bool,
        retire_id: u64,
    },
    /// Exit-only rendezvous. A normal request/BlockIn never waits here.
    Barrier(mpsc::Sender<()>),
    Shutdown,
}

pub(crate) struct Owner {
    tx: mpsc::Sender<Job>,
    thread: thread::JoinHandle<bool>,
}

impl Owner {
    pub(crate) fn spawn(reply_tx: mpsc::Sender<LoopMsg>) -> Result<Self, HostError> {
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("rvf-l1-linux-control".into())
            .spawn(move || {
                // Keep the registry outside the unwind boundary: a
                // catastrophic owner failure has not established that
                // audio teardown completed. Do not drop live ABI faces
                // behind the command thread's back. Fail the child closed;
                // process termination reclaims the deliberately leaked
                // faces. Normal retire/drop is always on this thread.
                let mut faces = HashMap::new();
                let result = catch_unwind(AssertUnwindSafe(|| serve(&rx, &reply_tx, &mut faces)));
                let clean = matches!(result, Ok(true));
                if !clean {
                    std::mem::forget(faces);
                    let _ = reply_tx.send(LoopMsg::UiDied);
                }
                clean
            })
            .map_err(|_| HostError::Ipc)?;
        Ok(Self { tx, thread })
    }

    /// On send failure the face is still dormant and returned to
    /// its original owner; never misrepresent that failure as a mint.
    pub(crate) fn install(&self, instance: u32, face: Face) -> Result<(), Face> {
        match self.tx.send(Job::Install { instance, face }) {
            Ok(()) => Ok(()),
            Err(mpsc::SendError(Job::Install { face, .. })) => Err(face),
            Err(_) => unreachable!("send returns the original unsent job"),
        }
    }

    pub(crate) fn request(
        &self,
        instance: u32,
        request: OwnerRequest,
        reply_id: u64,
    ) -> Result<(), HostError> {
        self.tx
            .send(Job::Request {
                instance,
                request,
                reply_id,
            })
            .map_err(|_| HostError::Ipc)
    }

    pub(crate) fn retire(&self, instance: u32, needs_deactivate: bool, retire_id: u64) -> bool {
        self.tx
            .send(Job::Retire {
                instance,
                needs_deactivate,
                retire_id,
            })
            .is_ok()
    }

    /// The exit path has already flushed every cancellation reply;
    /// wait for earlier hooks before tearing down any audio face.
    /// If the owner is wedged the parent retains its existing kill
    /// responsibility. A dead owner is not a teardown acknowledgement.
    pub(crate) fn barrier(&self) -> bool {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Job::Barrier(tx)).is_ok() && rx.recv().is_ok()
    }

    pub(crate) fn shutdown(self) -> bool {
        let sent = self.tx.send(Job::Shutdown).is_ok();
        matches!(self.thread.join(), Ok(true)) && sent
    }
}

fn serve(
    jobs: &mpsc::Receiver<Job>,
    replies: &mpsc::Sender<LoopMsg>,
    faces: &mut HashMap<u32, Face>,
) -> bool {
    while let Ok(job) = jobs.recv() {
        match job {
            Job::Install { instance, face } => {
                let Entry::Vacant(seat) = faces.entry(instance) else {
                    // A live seat must never be silently replaced.
                    return false;
                };
                seat.insert(face);
            }
            Job::Request {
                instance,
                request,
                reply_id,
            } => {
                let Some(face) = faces.get_mut(&instance) else {
                    // Install and requests share one FIFO. Missing a
                    // previously installed seat means the owner is no
                    // longer trustworthy; do not keep a zombie alive.
                    return false;
                };
                let result = match request {
                    OwnerRequest::Wire(request) => run_control_on_face(&mut **face, &request),
                    OwnerRequest::Service => run_service(&mut **face).map(ControlResult::Serviced),
                };
                if replies
                    .send(LoopMsg::ControlReply { reply_id, result })
                    .is_err()
                {
                    return false;
                }
            }
            Job::Retire {
                instance,
                needs_deactivate,
                retire_id,
            } => {
                let Some(mut face) = faces.remove(&instance) else {
                    // No face, no proof of teardown. Fail closed and
                    // leave the pending destroy's reply to the exit path.
                    return false;
                };
                if needs_deactivate {
                    let _ = guarded(&mut *face, ErasedControlPlugin::deactivate_control);
                }
                drop(face);
                if replies.send(LoopMsg::RetireDone { retire_id }).is_err() {
                    return false;
                }
            }
            Job::Barrier(ack) => {
                if ack.send(()).is_err() {
                    return false;
                }
            }
            Job::Shutdown => return faces.is_empty(),
        }
    }
    false
}
