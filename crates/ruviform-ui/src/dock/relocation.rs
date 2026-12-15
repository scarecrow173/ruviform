//! Explicit ordinary-view moves. Window lifecycle is observed, never polled in
//! a private event loop. The consumer still owns domain state and close policy.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use super::{
    DockError, DockProjection, DockProjectionError, DockTarget, DockTree, DockView, DockWorkspace,
    MoveReport, MoveToken, ViewInstanceId, WindowCloseDisposition,
};
use crate::view::{AttachEpoch, ComponentSpec, ViewError, ViewHost};
use crate::{DriverEvent, UiError, WindowDriver, WindowId, WindowLifecycle, WindowSpec};

/// Open an empty window, or return to a registered window without creating one.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum DockDestination {
    /// A new provisional window. Only this one can be destroyed on rollback.
    Detach(WindowSpec),
    /// An existing window, optionally with an anchor and drop zone.
    Redock(DockTarget),
}

/// Opaque operation identity, valid only in the originating workspace/session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockOperation {
    token: MoveToken,
    source: WindowId,
    target: WindowId,
}

impl DockOperation {
    /// Window that owns the view until the commit succeeds.
    #[must_use]
    pub const fn source(self) -> WindowId {
        self.source
    }
    /// Window reserved for this move.
    #[must_use]
    pub const fn target(self) -> WindowId {
        self.target
    }
}

/// Proof that both projections were prepared and the new target was mounted
/// on a private, input-inaccessible host. This is not an OS paint receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockMountReceipt {
    operation: DockOperation,
    epoch: AttachEpoch,
    generation: u64,
}

impl DockMountReceipt {
    /// Session-scoped move associated with this mount.
    #[must_use]
    pub const fn operation(self) -> DockOperation {
        self.operation
    }
    /// Runtime identity of the prepared target.
    #[must_use]
    pub const fn epoch(self) -> AttachEpoch {
        self.epoch
    }
    /// Mounted generation of the prepared target.
    #[must_use]
    pub const fn generation(self) -> u64 {
        self.generation
    }
}

/// A stale call never dismisses a newer move. Except for stale, busy and
/// not-ready calls, a failed pending move is rolled back before returning.
#[derive(Debug)]
#[non_exhaustive]
pub enum DockRelocationError {
    /// Another operation or cleanup is outstanding.
    Busy,
    /// The move or mount receipt no longer matches.
    Stale,
    /// Missing Created → Ready. The receipt remains usable.
    NotReady,
    /// Same-window changes belong to the regular Dock model.
    SameWindow,
    /// The driver's source or target disappeared.
    WindowLost(WindowId),
    /// The caller's injected deadline has been reached.
    Expired,
    /// Another edit invalidated the prepared source or target.
    LayoutChanged,
    /// The caller must supply fresh, unpublished hosts for the two windows.
    InvalidHost,
    /// No ordinary move can carry a native surface, even in an inactive tab.
    Unsupported,
    /// Underlying Dock transaction failed.
    Model(DockError),
    /// Invalid or missing consumer view.
    Projection(DockProjectionError),
    /// The host rejected a mount.
    Mount(ViewError),
    /// Window creation or adapter staging failed.
    Driver(UiError),
    /// A provisional window could not be retired; retry via the coordinator.
    Cleanup {
        /// The only window eligible for cleanup.
        window: WindowId,
        /// Driver rejection.
        error: UiError,
    },
}

impl fmt::Display for DockRelocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "dock relocation: {self:?}")
    }
}

impl std::error::Error for DockRelocationError {}

use DockRelocationError as Error;

struct Pending {
    op: DockOperation,
    view: ViewInstanceId,
    destination: DockTarget,
    provisional: bool,
    deadline: Duration,
    trees: [Option<DockTree>; 2],
    mounted: Option<(DockMountReceipt, [ViewHost; 2])>,
}

/// Serializes explicit cross-window moves for a single driver session.
///
/// Forward the driver's events to [`Self::observe`] from session start,
/// including those for existing windows. Call [`Self::begin`], prepare private
/// hosts via [`Self::mount`] (before or after Ready), then [`Self::commit`].
/// Supply current state by logical view ID and cancel if it changes after
/// staging. Drive [`Self::expire`] even when no window events arrive. No
/// implicit close decision, last-window exit or native surface transfer.
///
/// **RT contract:** UI thread only.
pub struct DockRelocator {
    workspace: DockWorkspace,
    namespace: String,
    // WindowId is never reused in this driver session. Existing windows
    // report Ready only once, not again for every re-dock.
    live: BTreeMap<WindowId, bool>,
    pending: Option<Pending>,
    cleanup: Option<WindowId>,
}

impl DockRelocator {
    /// Use the same stable projection namespace as the initial view mounts.
    #[must_use]
    pub fn new(workspace: DockWorkspace, namespace: impl Into<String>) -> Self {
        Self {
            workspace,
            namespace: namespace.into(),
            live: BTreeMap::new(),
            pending: None,
            cleanup: None,
        }
    }

    /// The authoritative layout, never the private preview.
    #[must_use]
    pub const fn workspace(&self) -> &DockWorkspace {
        &self.workspace
    }

    /// For existing model operations, e.g. caller-directed close disposition.
    /// Keep a newly created provisional window empty until publication.
    pub fn workspace_mut(&mut self) -> &mut DockWorkspace {
        &mut self.workspace
    }

    /// Track only Created/Ready/Destroyed. Duplicate or out-of-order Ready
    /// cannot trigger a commit. Destruction invalidates either end *before*
    /// the caller applies ordinary window-close policy.
    pub fn observe(
        &mut self,
        driver: &mut dyn WindowDriver,
        event: &DriverEvent,
    ) -> Result<(), Error> {
        let DriverEvent::Windowed { window, event } = event else {
            return Ok(());
        };
        match event {
            WindowLifecycle::Created => {
                if driver.windows().contains(window) {
                    self.live.entry(*window).or_insert(false);
                }
            }
            WindowLifecycle::Ready => {
                if let Some(ready) = self.live.get_mut(window) {
                    *ready = true;
                }
            }
            WindowLifecycle::Destroyed => {
                self.live.remove(window);
                if self.cleanup == Some(*window) {
                    self.forget_empty(*window);
                }
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.op.source == *window || p.op.target == *window)
                {
                    self.abort(driver, Some(*window))?;
                    return Err(Error::WindowLost(*window));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Start a transfer. The source must be live. The deadline and later
    /// `now` arguments share one caller-defined monotonic time origin.
    pub fn begin(
        &mut self,
        driver: &mut dyn WindowDriver,
        view: ViewInstanceId,
        destination: DockDestination,
        deadline: Duration,
        mut lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<DockOperation, Error> {
        if self.pending.is_some() || self.cleanup.is_some() {
            return Err(Error::Busy);
        }
        let ws = &mut self.workspace;
        let source = ws
            .owner_of(view)
            .ok_or(Error::Model(DockError::UnknownView { view }))?;
        if ws.is_transferring(view) {
            return Err(Error::Model(DockError::ViewBusy { view }));
        }
        if !driver.windows().contains(&source) {
            return Err(Error::WindowLost(source));
        }
        if self.live.get(&source) != Some(&true) {
            return Err(Error::NotReady);
        }
        // Preflight both subtrees before creating a window or locking a view.
        project(ws, source, &self.namespace, &mut lookup)?;
        let (destination, provisional) = match destination {
            DockDestination::Detach(spec) => {
                let window = driver.create_window(&spec).map_err(Error::Driver)?;
                if ws.is_registered(window) || self.live.contains_key(&window) {
                    return Err(Error::Driver(UiError::host(
                        "driver reused an existing window id",
                    )));
                }
                ws.register_window(window);
                (DockTarget::Window(window), true)
            }
            DockDestination::Redock(target) => {
                let window = target.window();
                if window == source {
                    return Err(Error::SameWindow);
                }
                if !driver.windows().contains(&window) {
                    return Err(Error::WindowLost(window));
                }
                project(ws, window, &self.namespace, &mut lookup)?;
                (target, false)
            }
        };
        let target = destination.window();
        let token = match ws.begin_move(view, destination) {
            Ok(token) => token,
            Err(error) => {
                if provisional {
                    self.cleanup = Some(target);
                    self.retry_cleanup(driver)?;
                }
                return Err(Error::Model(error));
            }
        };
        let op = DockOperation {
            token,
            source,
            target,
        };
        self.pending = Some(Pending {
            op,
            view,
            destination,
            provisional,
            deadline,
            trees: [ws.tree(source).cloned(), ws.tree(target).cloned()],
            mounted: None,
        });
        Ok(op)
    }

    /// Prepare both projections on **fresh**, unpublished window hosts
    /// (use the session's `AttachEpochAllocator`). An emptied source gets
    /// an unmounted host, not an implicit close. Caller supplies authoritative
    /// domain state, not a clone of the previous renderer's internal state.
    pub fn mount(
        &mut self,
        driver: &mut dyn WindowDriver,
        op: DockOperation,
        now: Duration,
        mut host: impl FnMut(WindowId) -> ViewHost,
        mut lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<DockMountReceipt, Error> {
        self.validate(driver, op, now)?;
        let pending = self.pending.as_mut().ok_or(Error::Stale)?;
        if pending.mounted.is_some() {
            return Err(Error::Busy);
        }
        let result = pending.prepare(&self.namespace, &mut host, &mut lookup);
        match result {
            Ok(hosts) => {
                let receipt = DockMountReceipt {
                    operation: op,
                    epoch: hosts[1].attach_epoch(),
                    generation: hosts[1].generation(),
                };
                pending.mounted = Some((receipt, hosts));
                Ok(receipt)
            }
            Err(error) => {
                self.abort(driver, None)?;
                Err(error)
            }
        }
    }

    /// True once both gates match. This hint never publishes; [`Self::commit`]
    /// rechecks liveness, layout and deadline even if it returned true.
    #[must_use]
    pub fn ready(&self, receipt: DockMountReceipt) -> bool {
        self.pending
            .as_ref()
            .and_then(|p| p.mounted.as_ref())
            .is_some_and(|(current, _)| *current == receipt)
            && self.live.get(&receipt.operation.target) == Some(&true)
    }

    /// Finish the move. Sample `now` before and after staging: a slow mount
    /// may itself miss the deadline. `stage` receives `[source, target]` hosts and must
    /// only prepare private adapter resources: **publish the returned pair
    /// only on success**. A headless caller can use `Ok` and directly swap
    /// the returned hosts. A failed stage is rolled back without a commit.
    pub fn commit<T>(
        &mut self,
        driver: &mut dyn WindowDriver,
        receipt: DockMountReceipt,
        mut now: impl FnMut() -> Duration,
        stage: impl FnOnce([ViewHost; 2]) -> Result<T, UiError>,
    ) -> Result<(MoveReport, T), Error> {
        let op = receipt.operation;
        self.validate(driver, op, now())?;
        let pending = self.pending.as_mut().ok_or(Error::Stale)?;
        if !pending
            .mounted
            .as_ref()
            .is_some_and(|(current, _)| *current == receipt)
        {
            return Err(Error::Stale);
        }
        if self.live.get(&op.target) != Some(&true) {
            return Err(Error::NotReady);
        }
        let (_, hosts) = pending.mounted.take().ok_or(Error::Stale)?;
        let staged = match stage(hosts) {
            Ok(staged) => staged,
            Err(error) => {
                self.abort(driver, None)?;
                return Err(Error::Driver(error));
            }
        };
        self.validate(driver, op, now())?;
        match self.workspace.commit_move(op.token) {
            Ok(report) => {
                self.pending = None;
                Ok((report, staged))
            }
            Err(error) => {
                self.abort(driver, None)?;
                Err(Error::Model(error))
            }
        }
    }

    /// Abort this operation only. An old operation cannot cancel a newer one.
    pub fn cancel(
        &mut self,
        driver: &mut dyn WindowDriver,
        op: DockOperation,
    ) -> Result<(), Error> {
        if self.pending.as_ref().is_none_or(|p| p.op != op) {
            return Err(Error::Stale);
        }
        self.abort(driver, None)
    }

    /// A tick or injected timer. No sleeping or implicit clock.
    pub fn expire(&mut self, driver: &mut dyn WindowDriver, now: Duration) -> Result<(), Error> {
        if self.pending.as_ref().is_some_and(|p| now >= p.deadline) {
            self.abort(driver, None)?;
            return Err(Error::Expired);
        }
        Ok(())
    }

    fn validate(
        &mut self,
        driver: &mut dyn WindowDriver,
        op: DockOperation,
        now: Duration,
    ) -> Result<(), Error> {
        let p = self
            .pending
            .as_ref()
            .filter(|p| p.op == op)
            .ok_or(Error::Stale)?;
        let windows = driver.windows();
        for (window, tree) in [op.source, op.target].into_iter().zip(&p.trees) {
            if !windows.contains(&window) {
                self.abort(driver, Some(window))?;
                return Err(Error::WindowLost(window));
            }
            if !self.workspace.is_registered(window) || self.workspace.tree(window) != tree.as_ref()
            {
                self.abort(driver, None)?;
                return Err(Error::LayoutChanged);
            }
        }
        self.expire(driver, now)
    }

    fn abort(
        &mut self,
        driver: &mut dyn WindowDriver,
        lost: Option<WindowId>,
    ) -> Result<(), Error> {
        let Some(p) = self.pending.take() else {
            return Ok(());
        };
        // A source removed by ordinary close policy already aborted its token.
        let _ = self.workspace.abort_move(p.op.token);
        if p.provisional {
            self.cleanup = Some(p.op.target);
            if lost == self.cleanup {
                self.forget_empty(p.op.target);
            } else {
                self.retry_cleanup(driver)?;
            }
        }
        Ok(())
    }

    fn forget_empty(&mut self, window: WindowId) {
        self.cleanup = None;
        self.live.remove(&window);
        if self.workspace.is_registered(window) && self.workspace.tree(window).is_none() {
            let _ = self
                .workspace
                .remove_window(window, WindowCloseDisposition::DetachViews);
        }
    }

    /// Retry cleanup after a driver rejection. Never destroy an existing
    /// destination or a temporary window that acquired unrelated content.
    pub fn retry_cleanup(&mut self, driver: &mut dyn WindowDriver) -> Result<(), Error> {
        if let Some(window) = self.cleanup {
            if self.workspace.tree(window).is_some() {
                self.cleanup = None;
                return Err(Error::LayoutChanged);
            }
            if driver.windows().contains(&window) {
                driver
                    .destroy_window(window)
                    .map_err(|error| Error::Cleanup { window, error })?;
            }
            self.forget_empty(window);
        }
        Ok(())
    }
}

impl Pending {
    fn prepare(
        &self,
        namespace: &str,
        host: &mut impl FnMut(WindowId) -> ViewHost,
        lookup: &mut impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<[ViewHost; 2], Error> {
        // Run the real move reducer on just the two unaffected copies. No
        // speculative TreeChanged/MoveCommitted reaches the live workspace.
        let windows = [self.op.source, self.op.target];
        let mut preview = DockWorkspace::new();
        for (window, tree) in windows.into_iter().zip(&self.trees) {
            preview.register_window(window);
            if let Some(tree) = tree {
                preview
                    .attach_tree(window, tree.clone())
                    .map_err(Error::Model)?;
            }
        }
        preview
            .move_view(self.view, self.destination)
            .map_err(Error::Model)?;
        let mut hosts = windows.map(host);
        if hosts[0].attach_epoch() == hosts[1].attach_epoch() {
            return Err(Error::InvalidHost);
        }
        for (window, host) in windows.into_iter().zip(&mut hosts) {
            if host.generation() != 0 {
                return Err(Error::InvalidHost);
            }
            if let Some(projection) = project(&preview, window, namespace, lookup)? {
                host.mount(projection.spec().clone())
                    .map_err(Error::Mount)?;
            }
        }
        Ok(hosts)
    }
}

fn project(
    workspace: &DockWorkspace,
    window: WindowId,
    namespace: &str,
    lookup: &mut impl FnMut(ViewInstanceId) -> Option<DockView>,
) -> Result<Option<DockProjection>, Error> {
    let projection =
        DockProjection::build(workspace, window, namespace, lookup).map_err(Error::Projection)?;
    if let Some(p) = &projection
        && ViewHost::validate_spec(p.spec())
            .map_err(Error::Mount)?
            .iter()
            .any(|(_, node)| matches!(node, ComponentSpec::NativeSlot(_)))
    {
        return Err(Error::Unsupported);
    }
    Ok(projection)
}
