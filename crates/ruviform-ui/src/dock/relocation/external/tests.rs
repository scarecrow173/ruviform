use super::*;
use crate::DockNode;
use crate::view::{
    A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec,
};
use std::{cell::Cell, time::Duration};

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}

fn definition(view: ViewInstanceId) -> DockView {
    DockView {
        title: format!("Tab {view}"),
        body: ComponentSpec::Label(LabelSpec {
            key: ComponentKey(format!("body-{view}")),
            text: format!("state-{view}"),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

const DEADLINE: Duration = Duration::from_secs(1);

struct Fixture {
    workspace: DockWorkspace,
    relocator: DockExternalRelocator,
    epochs: AttachEpochAllocator,
    source: WindowId,
    destination: WindowId,
    endpoints: [Option<DockHostStamp>; 2],
}

impl Fixture {
    fn new(provisional: bool) -> Self {
        let source = WindowId::new(1).unwrap();
        let destination = WindowId::new(2).unwrap();
        let mut workspace = DockWorkspace::new();
        workspace.register_window(source);
        workspace.register_window(destination);
        workspace
            .attach_tree(
                source,
                DockTree::new(DockNode::tabs(vec![id(1), id(2)], 1).unwrap()).unwrap(),
            )
            .unwrap();
        if !provisional {
            workspace
                .attach_tree(
                    destination,
                    DockTree::new(DockNode::tabs(vec![id(3)], 0).unwrap()).unwrap(),
                )
                .unwrap();
        }
        let mut relocator = DockExternalRelocator::new("test");
        relocator
            .project(&workspace, source, |v| Some(definition(v)))
            .unwrap();
        relocator
            .project(&workspace, destination, |v| Some(definition(v)))
            .unwrap();
        let mut epochs = AttachEpochAllocator::new();
        let endpoints = [
            Some(DockHostStamp {
                epoch: epochs.mint(),
                generation: 1,
            }),
            (!provisional).then(|| DockHostStamp {
                epoch: epochs.mint(),
                generation: 1,
            }),
        ];
        Self {
            workspace,
            relocator,
            epochs,
            source,
            destination,
            endpoints,
        }
    }

    fn request(&mut self) -> DockExternalRequest {
        DockExternalRequest {
            token: self
                .workspace
                .begin_move(id(2), DockTarget::Window(self.destination))
                .unwrap(),
            deadline: DEADLINE,
            provisional: self.endpoints[1].is_none(),
            endpoints: self.endpoints,
        }
    }

    fn prepare(&mut self) -> DockExternalMount {
        let request = self.request();
        self.relocator
            .prepare(
                &mut self.workspace,
                request,
                |w| ViewHost::new(id(100 + w.get()), self.epochs.mint()),
                |v| Some(definition(v)),
            )
            .unwrap()
    }

    fn authority(&mut self, request: DockExternalAuthority) -> Result<DockExternalDecision, Error> {
        match request {
            DockExternalAuthority::Commit(permit) => self
                .relocator
                .commit(&mut self.workspace, permit)
                .map(DockExternalDecision::Committed),
            DockExternalAuthority::Abort(permit) => self
                .relocator
                .abort(&mut self.workspace, permit)
                .map(DockExternalDecision::Aborted),
        }
    }

    fn assert_old(&self) {
        assert_eq!(self.workspace.owner_of(id(2)), Some(self.source));
        assert!(!self.workspace.is_transferring(id(2)));
        assert_eq!(
            self.workspace
                .tree(self.source)
                .unwrap()
                .views()
                .collect::<Vec<_>>(),
            [id(1), id(2)]
        );
        if self.endpoints[1].is_some() {
            assert_eq!(
                self.workspace
                    .tree(self.destination)
                    .unwrap()
                    .views()
                    .collect::<Vec<_>>(),
                [id(3)]
            );
        } else {
            assert!(self.workspace.tree(self.destination).is_none());
        }
    }
}

#[test]
fn private_pair_is_not_committed_until_both_hosts_stage() {
    let mut f = Fixture::new(false);
    let before = f.workspace.tree(f.source).unwrap().clone();
    let mount = f.prepare();
    let old = f.relocator.projection(f.source).unwrap().spec().clone();
    assert_eq!(f.workspace.owner_of(id(2)), Some(f.source));
    assert_eq!(f.workspace.tree(f.source), Some(&before));
    assert_eq!(f.relocator.projection(f.source).unwrap().spec(), &old);
    let staged = Cell::new(false);
    let (report, ()) = mount
        .finish(
            || Duration::ZERO,
            |hosts| {
                assert_eq!(hosts.map(|h| h.generation()), [1, 1]);
                staged.set(true);
                Ok(())
            },
            |op| {
                assert!(staged.get());
                assert_eq!(f.workspace.tree(f.source), Some(&before));
                f.authority(op)
            },
        )
        .unwrap();
    assert_eq!(report.from, Some(f.source));
    assert_eq!(report.to, f.destination);
    assert_eq!(f.workspace.owner_of(id(2)), Some(f.destination));
    assert_eq!(
        f.workspace
            .tree(f.source)
            .unwrap()
            .views()
            .collect::<Vec<_>>(),
        [id(1)]
    );
    assert_eq!(
        f.workspace
            .tree(f.destination)
            .unwrap()
            .views()
            .collect::<Vec<_>>(),
        [id(3), id(2)]
    );
    assert!(!f.workspace.is_transferring(id(2)));
    assert_ne!(f.relocator.projection(f.source).unwrap().spec(), &old);
}

#[test]
fn stage_and_commit_rejection_keep_both_old_trees_and_projection() {
    for reject_stage in [true, false] {
        let mut f = Fixture::new(false);
        let old = f.relocator.projection(f.source).unwrap().spec().clone();
        let mount = f.prepare();
        let attempts = Cell::new(0);
        let result = mount
            .finish(
                || Duration::ZERO,
                |_| {
                    if reject_stage {
                        Err(UiError::host("private stage failed"))
                    } else {
                        Ok(())
                    }
                },
                |op| match op {
                    DockExternalAuthority::Commit(_) => {
                        attempts.set(attempts.get() + 1);
                        Err(Error::Busy)
                    }
                    _ => f.authority(op),
                },
            )
            .unwrap_err();
        assert!(matches!(
            result.rollback,
            DockExternalRollback::Aborted { cleanup: None }
        ));
        assert_eq!(attempts.get(), usize::from(!reject_stage));
        f.assert_old();
        assert_eq!(f.relocator.projection(f.source).unwrap().spec(), &old);
    }
}

#[test]
fn expiry_before_or_after_stage_aborts_only_the_pending_token() {
    for expires_before_stage in [true, false] {
        let mut f = Fixture::new(true);
        let mount = f.prepare();
        let stage = Cell::new(false);
        let result = mount
            .finish(
                || {
                    if stage.get() || expires_before_stage {
                        DEADLINE
                    } else {
                        Duration::ZERO
                    }
                },
                |_| {
                    stage.set(true);
                    Ok(())
                },
                |op| {
                    assert!(matches!(op, DockExternalAuthority::Abort(_)));
                    f.authority(op)
                },
            )
            .unwrap_err();
        assert!(matches!(result.cause, Error::Expired));
        assert_eq!(stage.get(), !expires_before_stage);
        assert_eq!(result.cleanup_window(), Some(f.destination));
        f.assert_old();
    }
}

#[test]
fn stale_target_edit_is_preserved_and_foreign_token_cannot_commit() {
    let mut f = Fixture::new(false);
    let mount = f.prepare();
    f.workspace
        .attach_view(id(4), DockTarget::Window(f.destination))
        .unwrap();
    let target = f.workspace.tree(f.destination).unwrap().clone();
    let failure = mount
        .finish(|| Duration::ZERO, |_| Ok(()), |op| f.authority(op))
        .unwrap_err();
    assert!(matches!(failure.cause, Error::LayoutChanged));
    assert!(matches!(
        failure.rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    assert_eq!(f.workspace.tree(f.destination), Some(&target));
    assert_eq!(f.workspace.owner_of(id(2)), Some(f.source));
    assert!(!f.workspace.is_transferring(id(2)));

    let mut foreign = Fixture::new(false);
    let request = foreign.request();
    let failure = f
        .relocator
        .prepare(
            &mut foreign.workspace,
            request,
            |w| ViewHost::new(id(100 + w.get()), f.epochs.mint()),
            |v| Some(definition(v)),
        )
        .err()
        .unwrap();
    assert!(matches!(failure.cause, Error::Stale));
    assert!(matches!(
        failure.rollback,
        DockExternalRollback::NotAttempted
    ));
    assert!(foreign.workspace.is_transferring(id(2)));
    foreign.workspace.abort_move(request.token).unwrap();
    foreign.assert_old();
}

#[test]
fn prepare_failure_mints_no_permit_and_retains_cleanup_hint() {
    let mut f = Fixture::new(true);
    let request = f.request();
    let old_epoch = f.endpoints[0].unwrap().epoch;
    let rejection = f
        .relocator
        .prepare(
            &mut f.workspace,
            request,
            |w| ViewHost::new(id(100 + w.get()), old_epoch),
            |v| Some(definition(v)),
        )
        .err()
        .unwrap();
    assert!(matches!(rejection.cause, Error::InvalidHost));
    assert_eq!(rejection.cleanup_window(), Some(f.destination));
    f.assert_old();
}

#[test]
fn abort_not_confirmed_never_claims_rollback() {
    let mut f = Fixture::new(false);
    let mount = f.prepare();
    let failure = mount
        .finish(|| DEADLINE, |_| Ok(()), |_| Err(Error::Busy))
        .unwrap_err();
    assert!(matches!(
        failure.rollback,
        DockExternalRollback::Failed(error) if matches!(*error, Error::Busy)
    ));
    assert!(f.workspace.is_transferring(id(2)));
    assert_eq!(f.workspace.owner_of(id(2)), Some(f.source));
}

#[test]
fn cancelled_or_stale_token_never_retires_a_newer_window_transfer() {
    let mut f = Fixture::new(true);
    let mount = f.prepare();
    let old_token = mount.receipt().operation().token;
    f.workspace.abort_move(old_token).unwrap();
    let newer = f
        .workspace
        .begin_move(id(2), DockTarget::Window(f.destination))
        .unwrap();
    assert_ne!(old_token, newer);
    assert_eq!(mount.cancel(|op| f.authority(op)).unwrap(), None);
    assert!(f.workspace.is_transferring(id(2)));
    assert!(f.workspace.is_registered(f.destination));
    f.workspace.abort_move(newer).unwrap();
    f.assert_old();

    let mount = f.prepare();
    assert_eq!(
        mount.cancel(|op| f.authority(op)).unwrap(),
        Some(f.destination)
    );
    f.assert_old();
}

#[test]
fn overlapping_external_model_token_and_lost_target_fail_closed() {
    let mut f = Fixture::new(false);
    let earlier = f
        .workspace
        .begin_move(id(3), DockTarget::Window(f.source))
        .unwrap();
    let request = f.request();
    let rejected = f
        .relocator
        .prepare(
            &mut f.workspace,
            request,
            |w| ViewHost::new(id(100 + w.get()), f.epochs.mint()),
            |v| Some(definition(v)),
        )
        .err()
        .unwrap();
    assert!(matches!(rejected.cause, Error::Busy));
    assert!(matches!(
        rejected.rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    assert!(f.workspace.is_transferring(id(3)));
    assert!(!f.workspace.is_transferring(id(2)));
    f.workspace.abort_move(earlier).unwrap();
    f.assert_old();

    let mount = f.prepare();
    f.workspace
        .remove_window(f.destination, crate::WindowCloseDisposition::DetachViews)
        .unwrap();
    let failure = mount
        .finish(|| Duration::ZERO, |_| Ok(()), |op| f.authority(op))
        .unwrap_err();
    assert!(matches!(failure.cause, Error::WindowLost(w) if w == f.destination));
    assert!(matches!(
        failure.rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    assert_eq!(f.workspace.owner_of(id(2)), Some(f.source));
    assert!(!f.workspace.is_transferring(id(2)));
}
