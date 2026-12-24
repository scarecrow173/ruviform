//! Ordinary dock transfers whose model authority remains in the consumer.
//! The opaque permits and proofs connect private staged hosts to exactly the
//! originating workspace/token. Neither the SDK nor the adapter owns a copy
//! of the consumer's live layout.

use super::{
    DockMountReceipt, DockOperation, DockProjection, DockTarget, DockTree, DockView, DockWorkspace,
    Error, Interaction, MoveReport, MoveToken, Pending, ViewInstanceId, project,
};
use crate::behavior::CommandIntent;
use crate::dock::relocation_interaction::DockChange;
use crate::view::{AttachEpoch, ViewHost, ViewSpec};
use crate::{UiError, WindowId};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// Identity of an already published endpoint host, not a model/layout id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockHostStamp {
    /// Session-minted host epoch.
    pub epoch: AttachEpoch,
    /// Current mounted generation.
    pub generation: u64,
}

/// Prepare an already begun ordinary cross-window move. Source and target
/// belong to the consumer's existing workspace. For a newly reserved empty
/// target, declare it provisional and retain its usual close lifecycle.
#[derive(Debug, Clone, Copy)]
pub struct DockExternalRequest {
    /// Token from the authoritative workspace's `begin_move`.
    pub token: MoveToken,
    /// Same monotonic time origin as the finish operation.
    pub deadline: Duration,
    /// True only for a newly reserved, empty destination window.
    pub provisional: bool,
    /// Published source/target host stamps in that order. A fixture/empty
    /// target may have no mounted host; a source may not.
    pub endpoints: [Option<DockHostStamp>; 2],
}

#[derive(Debug)]
struct Stamp {
    workspace: Weak<()>,
    op: DockOperation,
    view: ViewInstanceId,
    target: DockTarget,
    before: [Option<DockTree>; 2],
    published: [Option<ViewSpec>; 2],
    deadline: Duration,
    provisional: bool,
    endpoints: [Option<DockHostStamp>; 2],
}

impl Stamp {
    fn same_workspace(&self, workspace: &DockWorkspace) -> bool {
        self.workspace.ptr_eq(&Arc::downgrade(&workspace.authority))
    }

    fn validate(&self, workspace: &DockWorkspace, now: Duration) -> Result<(), Error> {
        if !self.same_workspace(workspace) {
            return Err(Error::Stale);
        }
        for (window, tree) in [self.op.source, self.op.target]
            .into_iter()
            .zip(&self.before)
        {
            if !workspace.is_registered(window) {
                return Err(Error::WindowLost(window));
            }
            if workspace.tree(window) != tree.as_ref() {
                return Err(Error::LayoutChanged);
            }
        }
        let pending = workspace
            .pending
            .get(&self.op.token.0)
            .ok_or(Error::Stale)?;
        if pending.view != self.view || pending.target != self.target {
            return Err(Error::Stale);
        }
        if workspace.owner_of(self.view) != Some(self.op.source) {
            return Err(Error::LayoutChanged);
        }
        if now >= self.deadline {
            return Err(Error::Expired);
        }
        Ok(())
    }

    fn cleanup_window(&self, workspace: &DockWorkspace) -> Option<WindowId> {
        provisional_cleanup(workspace, self.op.target, self.provisional)
    }
}

struct ExternalPending {
    stamp: Arc<Stamp>,
    projections: [Option<DockProjection>; 2],
}

/// Model commit permission minted only after both actual adapter resources
/// are staged. Its private stamp and sampled clock cannot be substituted.
#[derive(Debug)]
pub struct DockExternalCommit {
    stamp: Arc<Stamp>,
    now: Duration,
}

/// Cancellation permission for the same exact prepared move.
#[derive(Debug)]
pub struct DockExternalAbort {
    stamp: Arc<Stamp>,
}

/// Proof that the originating workspace committed the exact token.
#[derive(Debug)]
pub struct DockExternalCommitted {
    stamp: Arc<Stamp>,
    report: MoveReport,
}

/// Proof that the exact pending operation was retired. The caller owns
/// window lifecycle; an empty provisional target can now be destroyed.
#[derive(Debug)]
pub struct DockExternalAborted {
    stamp: Arc<Stamp>,
    cleanup: Option<WindowId>,
}

/// An external authority is asked to commit only after both roots are
/// staged, or to abort that exact operation. Its response must come from
/// the corresponding methods on the same external relocator/workspace.
#[non_exhaustive]
#[derive(Debug)]
pub enum DockExternalAuthority {
    /// Validate and commit against the live authoritative model.
    Commit(DockExternalCommit),
    /// Retire only this exact pending token.
    Abort(DockExternalAbort),
}

/// Opaque model-authority proofs returned to the adapter.
#[non_exhaustive]
#[derive(Debug)]
pub enum DockExternalDecision {
    /// A commit, not a paint receipt.
    Committed(DockExternalCommitted),
    /// Pending operation retired, no model move published.
    Aborted(DockExternalAborted),
}

/// Failure paths distinguish rollback from failure to reach the authority.
/// Provisional window cleanup remains explicit; a caller may retry.
#[non_exhaustive]
#[derive(Debug)]
pub enum DockExternalRollback {
    /// The caller must resolve a token not accepted by this coordinator.
    NotAttempted,
    /// The exact operation was aborted; any eligible empty provisional
    /// destination can be closed using ordinary window lifecycle.
    Aborted {
        /// Empty provisional destination, if any.
        cleanup: Option<WindowId>,
    },
    /// The authority did not confirm abort; do not claim rollback.
    Failed(Box<Error>),
}

/// An unsuccessful external publication.
#[derive(Debug)]
pub struct DockExternalFailure {
    /// Original reason publication was not completed.
    pub cause: Error,
    /// Independently confirmed rollback outcome.
    pub rollback: DockExternalRollback,
    /// Driver rejection while retiring an eligible provisional window.
    /// The confirmed model rollback remains distinct; retry cleanup.
    pub cleanup_error: Option<UiError>,
}

impl std::fmt::Display for DockExternalFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}; rollback: {:?}; cleanup: {:?}",
            self.cause, self.rollback, self.cleanup_error
        )
    }
}

impl std::error::Error for DockExternalFailure {}

impl From<Error> for DockExternalFailure {
    fn from(error: Error) -> Self {
        Self::unaccepted(error)
    }
}

impl DockExternalFailure {
    fn unaccepted(cause: Error) -> Self {
        Self {
            cause,
            rollback: DockExternalRollback::NotAttempted,
            cleanup_error: None,
        }
    }

    /// Window to retire after a confirmed abort, never a populated target.
    #[must_use]
    pub const fn cleanup_window(&self) -> Option<WindowId> {
        match &self.rollback {
            DockExternalRollback::Aborted { cleanup } => *cleanup,
            _ => None,
        }
    }
}

/// The borrowed-authority counterpart to `DockRelocator`. It owns
/// published interactive projection metadata and one pending private pair,
/// never a second live `DockWorkspace`. UI thread; non-RT.
pub struct DockExternalRelocator {
    namespace: String,
    interaction: Interaction,
    authority: Option<Weak<()>>,
    pending: Option<ExternalPending>,
}

impl DockExternalRelocator {
    /// Stable projection namespace for a single UI session.
    #[must_use]
    pub fn new(namespace: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
            interaction: Interaction::default(),
            authority: None,
            pending: None,
        }
    }

    /// Same tab/split policy as the owned relocation coordinator.
    #[must_use]
    pub fn with_interaction_limits(
        mut self,
        limits: impl Fn(WindowId, &super::super::DockPath) -> Option<crate::view::SplitterLimits>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.interaction.enable(Box::new(limits));
        self
    }

    fn bind(&mut self, workspace: &DockWorkspace) -> Result<(), Error> {
        let authority = Arc::downgrade(&workspace.authority);
        if let Some(bound) = &self.authority {
            if !authority.ptr_eq(bound) {
                return Err(Error::Stale);
            }
        } else {
            self.authority = Some(authority);
        }
        Ok(())
    }

    fn require_idle(&self, window: WindowId) -> Result<(), Error> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.stamp.op.source == window || p.stamp.op.target == window)
        {
            Err(Error::Busy)
        } else {
            Ok(())
        }
    }

    /// Build the published projection of the consumer's actual model.
    ///
    /// # Errors
    /// Busy endpoint or invalid projection.
    pub fn project(
        &mut self,
        workspace: &DockWorkspace,
        window: WindowId,
        mut lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<Option<&DockProjection>, Error> {
        self.bind(workspace)?;
        self.require_idle(window)?;
        let projection = self
            .interaction
            .build(workspace, window, &self.namespace, &mut lookup)
            .map_err(Error::Projection)?;
        self.interaction.publish(window, projection);
        Ok(self.projection(window))
    }

    /// Current committed projection, never the unpublished prepared pair.
    #[must_use]
    pub fn projection(&self, window: WindowId) -> Option<&DockProjection> {
        self.interaction.get(window)
    }

    /// Reduce an action against the real external workspace.
    ///
    /// # Errors
    /// Busy, stale or malformed matching selection/drag/split action.
    pub fn apply_action(
        &mut self,
        workspace: &mut DockWorkspace,
        window: WindowId,
        intent: &CommandIntent,
    ) -> Result<Option<DockChange>, Error> {
        self.bind(workspace)?;
        self.require_idle(window)?;
        self.interaction
            .reduce(workspace, window, intent)
            .map_err(Error::Projection)
    }

    /// Recheck the captured drop against this authority's currently
    /// published projection and real model. The capturing adapter has
    /// already checked its desktop/frame; this consumes the release once.
    ///
    /// # Errors
    /// Busy controller, foreign authority, stale model/projection/drop.
    pub fn validate_drop(
        &mut self,
        workspace: &DockWorkspace,
        release: super::super::DockDrop,
    ) -> Result<super::super::ValidatedDockDrop, Error> {
        self.bind(workspace)?;
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        release.validate_model(workspace, |window| self.projection(window))
    }

    /// Prepare the exact move authorized by a captured release. The caller
    /// may reserve a fresh empty window for Detach, but cannot substitute a
    /// different view, authority, target or changed model snapshot.
    ///
    /// # Errors
    /// A mismatched release is not accepted and leaves token ownership with
    /// the caller. Other failures follow the normal preparation contract.
    pub fn prepare_drop(
        &mut self,
        workspace: &mut DockWorkspace,
        release: super::super::ValidatedDockDrop,
        request: DockExternalRequest,
        host: impl FnMut(WindowId) -> ViewHost,
        lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<DockExternalMount, DockExternalFailure> {
        release.check_move(workspace, request.token, request.provisional)?;
        self.prepare(workspace, request, host, lookup)
    }

    /// Prepare fresh private hosts from an existing model token. Callers
    /// already own the destination lifecycle, including registering any
    /// provisional window. Each populated endpoint must already have a
    /// published controller projection. On accepted preparation failure the exact
    /// token is aborted before returning, with an empty-window cleanup hint.
    ///
    /// # Errors
    /// Busy/unrecognized token (unaccepted), invalid host/projection,
    /// stale/lost model endpoints or ordinary/native surface mismatch.
    pub fn prepare(
        &mut self,
        workspace: &mut DockWorkspace,
        request: DockExternalRequest,
        mut host: impl FnMut(WindowId) -> ViewHost,
        mut lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<DockExternalMount, DockExternalFailure> {
        self.bind(workspace)
            .map_err(DockExternalFailure::unaccepted)?;
        if self.pending.is_some() {
            return Err(DockExternalFailure::unaccepted(Error::Busy));
        }
        let entry = workspace
            .pending
            .get(&request.token.0)
            .ok_or_else(|| DockExternalFailure::unaccepted(Error::Stale))?;
        let view = entry.view;
        let target = entry.target;
        let destination = target.window();
        let Some(source) = workspace.owner_of(view) else {
            return Err(preparation_failed(
                workspace,
                request,
                destination,
                Error::Stale,
            ));
        };
        let op = DockOperation {
            token: request.token,
            source,
            target: destination,
        };
        let before = [
            workspace.tree(source).cloned(),
            workspace.tree(destination).cloned(),
        ];
        let stamp = Arc::new(Stamp {
            workspace: Arc::downgrade(&workspace.authority),
            op,
            view,
            target,
            before: before.clone(),
            published: [source, destination].map(|w| self.projection(w).map(|p| p.spec().clone())),
            deadline: request.deadline,
            provisional: request.provisional,
            endpoints: request.endpoints,
        });
        let prepared = self.prepare_pair(workspace, &stamp, before, &mut host, &mut lookup);
        let (hosts, projections) = match prepared {
            Ok(pair) => pair,
            Err(error) => return Err(preparation_failed(workspace, request, destination, error)),
        };
        let receipt = DockMountReceipt {
            operation: op,
            epoch: hosts[1].attach_epoch(),
            generation: hosts[1].generation(),
        };
        self.pending = Some(ExternalPending {
            stamp: Arc::clone(&stamp),
            projections,
        });
        Ok(DockExternalMount {
            stamp,
            receipt,
            hosts,
        })
    }

    fn prepare_pair(
        &mut self,
        workspace: &DockWorkspace,
        stamp: &Stamp,
        before: [Option<DockTree>; 2],
        host: &mut impl FnMut(WindowId) -> ViewHost,
        lookup: &mut impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<([ViewHost; 2], [Option<DockProjection>; 2]), Error> {
        let op = stamp.op;
        if op.source == op.target {
            return Err(Error::SameWindow);
        }
        if !workspace.is_registered(op.target) {
            return Err(Error::WindowLost(op.target));
        }
        if workspace.pending.iter().any(|(token, pending)| {
            *token != op.token.0
                && ([op.source, op.target].contains(&pending.target.window())
                    || workspace
                        .owner_of(pending.view)
                        .is_some_and(|owner| [op.source, op.target].contains(&owner)))
        }) {
            return Err(Error::Busy);
        }
        if stamp.endpoints[0].is_none()
            || stamp.published[0].is_none()
            || (before[1].is_some() && stamp.published[1].is_none())
            || (before[1].is_some() && stamp.endpoints[1].is_none())
            || (stamp.provisional && (before[1].is_some() || stamp.endpoints[1].is_some()))
        {
            return Err(Error::InvalidHost);
        }
        // The owned coordinator uses the same preflight and exact reducer.
        project(workspace, op.source, &self.namespace, lookup)?;
        project(workspace, op.target, &self.namespace, lookup)?;
        let pending = Pending {
            op,
            view: stamp.view,
            destination: stamp.target,
            provisional: stamp.provisional,
            deadline: stamp.deadline,
            trees: before,
            mounted: None,
        };
        let (hosts, projections) =
            pending.prepare(&self.namespace, &mut self.interaction, host, lookup)?;
        if hosts.iter().any(|host| {
            stamp
                .endpoints
                .iter()
                .flatten()
                .any(|old| old.epoch == host.attach_epoch())
        }) {
            return Err(Error::InvalidHost);
        }
        Ok((hosts, projections))
    }

    fn matched(&self, workspace: &DockWorkspace, stamp: &Arc<Stamp>) -> Result<(), Error> {
        if !stamp.same_workspace(workspace)
            || !self
                .pending
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.stamp, stamp))
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Use only the permission delivered by the private staging adapter.
    /// A valid proof guarantees this exact model commit and publishes the
    /// corresponding projection metadata in the authority.
    ///
    /// # Errors
    /// Stale/foreign permission, changed layout, lost endpoint, expiry,
    /// or model rejection. Failure does not bless the private hosts.
    pub fn commit(
        &mut self,
        workspace: &mut DockWorkspace,
        permit: DockExternalCommit,
    ) -> Result<DockExternalCommitted, Error> {
        self.matched(workspace, &permit.stamp)?;
        permit.stamp.validate(workspace, permit.now)?;
        let pending = self.pending.take().ok_or(Error::Stale)?;
        let report = match workspace.commit_move(permit.stamp.op.token) {
            Ok(report) => report,
            Err(error) => {
                self.pending = Some(pending);
                return Err(Error::Model(error));
            }
        };
        for (window, projection) in [permit.stamp.op.source, permit.stamp.op.target]
            .into_iter()
            .zip(pending.projections)
        {
            self.interaction.publish(window, projection);
        }
        Ok(DockExternalCommitted {
            stamp: permit.stamp,
            report,
        })
    }

    /// Retire only the prepared token. A disappeared source may already
    /// have been handled by normal close policy. A model which committed
    /// without a matching publication cannot be reported as aborted.
    ///
    /// # Errors
    /// Foreign/stale permission or a model that moved without publication.
    pub fn abort(
        &mut self,
        workspace: &mut DockWorkspace,
        permit: DockExternalAbort,
    ) -> Result<DockExternalAborted, Error> {
        self.matched(workspace, &permit.stamp)?;
        let stamp = permit.stamp;
        if workspace.owner_of(stamp.view) == Some(stamp.op.target) {
            return Err(Error::LayoutChanged);
        }
        if let Some(entry) = workspace.pending.get(&stamp.op.token.0) {
            if entry.view != stamp.view || entry.target != stamp.target {
                return Err(Error::Stale);
            }
            workspace.abort_move(stamp.op.token).map_err(Error::Model)?;
        }
        self.pending = None;
        let cleanup = stamp.cleanup_window(workspace);
        Ok(DockExternalAborted { stamp, cleanup })
    }
}

fn provisional_cleanup(
    workspace: &DockWorkspace,
    target: WindowId,
    provisional: bool,
) -> Option<WindowId> {
    (provisional
        && workspace.is_registered(target)
        && workspace.tree(target).is_none()
        && !workspace
            .pending
            .values()
            .any(|p| p.target.window() == target || workspace.owner_of(p.view) == Some(target)))
    .then_some(target)
}

fn preparation_failed(
    workspace: &mut DockWorkspace,
    request: DockExternalRequest,
    destination: WindowId,
    cause: Error,
) -> DockExternalFailure {
    let rollback = match workspace.abort_move(request.token) {
        Ok(()) => DockExternalRollback::Aborted {
            cleanup: provisional_cleanup(workspace, destination, request.provisional),
        },
        Err(error) => DockExternalRollback::Failed(Box::new(Error::Model(error))),
    };
    DockExternalFailure {
        cause,
        rollback,
        cleanup_error: None,
    }
}

/// Prepared, privately mounted roots bound to one external controller and
/// workspace. Move-only; it cannot be reused after finish or cancellation.
#[must_use = "finish or cancel the prepared move"]
pub struct DockExternalMount {
    stamp: Arc<Stamp>,
    receipt: DockMountReceipt,
    hosts: [ViewHost; 2],
}

impl DockExternalMount {
    /// Target host mount receipt; not proof of publication.
    #[must_use]
    pub const fn receipt(&self) -> DockMountReceipt {
        self.receipt
    }

    /// The two old endpoint host identities for adapter revalidation.
    #[must_use]
    pub fn endpoints(&self) -> [Option<DockHostStamp>; 2] {
        self.stamp.endpoints
    }

    /// The exact previously published model projections. A normal host
    /// update deliberately keeps attach epoch and generation, so adapters
    /// must also recheck these current specs, when present, around staging.
    #[must_use]
    pub fn published_specs(&self) -> [Option<&ViewSpec>; 2] {
        self.stamp.published.each_ref().map(Option::as_ref)
    }

    /// Stage both private hosts first. Only then mint commit permission;
    /// a validated proof is required before the adapter may publish.
    /// On failure, obtain an abort proof separately. The adapter owns
    /// real endpoint/Ready/old-host validation immediately around stage.
    ///
    /// `authority` must run only the model operation, synchronously in the
    /// same UI turn, and must not reenter the driver or publish UI itself.
    /// After this returns success no fallible adapter work may precede
    /// publication of the already staged pair.
    ///
    /// # Errors
    /// Expiry, stage failure, authority rejection/stale proof; rollback
    /// outcome is explicit and never inferred from a failed call alone.
    pub fn finish<T>(
        self,
        mut now: impl FnMut() -> Duration,
        stage: impl FnOnce([ViewHost; 2]) -> Result<T, UiError>,
        mut authority: impl FnMut(DockExternalAuthority) -> Result<DockExternalDecision, Error>,
    ) -> Result<(MoveReport, T), DockExternalFailure> {
        let stamp = self.stamp;
        if now() >= stamp.deadline {
            return Err(failed(stamp, Error::Expired, &mut authority));
        }
        let staged = match stage(self.hosts) {
            Ok(staged) => staged,
            Err(error) => return Err(failed(stamp, Error::Driver(error), &mut authority)),
        };
        let time = now();
        if time >= stamp.deadline {
            return Err(failed(stamp, Error::Expired, &mut authority));
        }
        match authority(DockExternalAuthority::Commit(DockExternalCommit {
            stamp: Arc::clone(&stamp),
            now: time,
        })) {
            Ok(DockExternalDecision::Committed(proof)) if Arc::ptr_eq(&proof.stamp, &stamp) => {
                Ok((proof.report, staged))
            }
            Ok(_) => Err(failed(stamp, Error::Stale, &mut authority)),
            Err(error) => Err(failed(stamp, error, &mut authority)),
        }
    }

    /// Cancel before stage, with the same exact authority proof requirement.
    ///
    /// # Errors
    /// The authority cannot confirm cancellation.
    pub fn cancel(
        self,
        mut authority: impl FnMut(DockExternalAuthority) -> Result<DockExternalDecision, Error>,
    ) -> Result<Option<WindowId>, Error> {
        abort_exact(self.stamp, &mut authority)
    }
}

fn abort_exact(
    stamp: Arc<Stamp>,
    authority: &mut impl FnMut(DockExternalAuthority) -> Result<DockExternalDecision, Error>,
) -> Result<Option<WindowId>, Error> {
    let identity = Arc::downgrade(&stamp);
    match authority(DockExternalAuthority::Abort(DockExternalAbort { stamp }))? {
        DockExternalDecision::Aborted(proof) if identity.ptr_eq(&Arc::downgrade(&proof.stamp)) => {
            Ok(proof.cleanup)
        }
        _ => Err(Error::Stale),
    }
}

fn failed(
    stamp: Arc<Stamp>,
    cause: Error,
    authority: &mut impl FnMut(DockExternalAuthority) -> Result<DockExternalDecision, Error>,
) -> DockExternalFailure {
    let rollback = match abort_exact(stamp, authority) {
        Ok(cleanup) => DockExternalRollback::Aborted { cleanup },
        Err(error) => DockExternalRollback::Failed(Box::new(error)),
    };
    DockExternalFailure {
        cause,
        rollback,
        cleanup_error: None,
    }
}

#[cfg(test)]
mod tests;
