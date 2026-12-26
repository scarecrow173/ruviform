//! Publish an ordinary Dock move in one UI turn. In particular, a bare
//! `WindowDriver` reservation has a fixture root: queueing `update_view` on
//! that root would not mount anything.
use super::{AppRoot, GpuiDriver, Op, ViewContent, ViewMount, ViewMountPin, cancelled, mount_view};
use crate::painted::ComponentBounds;
use crate::render::RvfView;
use gpui::{App, Entity};
use ruviform_ui::view::{ViewHost, ViewSpec};
use ruviform_ui::{
    DockExternalAuthority, DockExternalDecision, DockExternalFailure, DockExternalMount,
    DockHostStamp, DockMountReceipt, DockOperation, DockRelocationError, DockRelocator, MoveReport,
    UiError, WindowDriver, WindowId,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// Source state immediately after an external dock publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DockPublishedSource {
    /// Other views remain in the source projection.
    Occupied(ViewMountPin),
    /// No dock views remain. `Some` identifies the installed empty root;
    /// `None` means there is no host. GPUI currently retains the empty root.
    Empty(Option<ViewMountPin>),
}

/// Identities of both installed hosts, not a paint acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockPublishedPair {
    /// Operation that staged and published these roots.
    pub operation: DockOperation,
    /// Model handoff for the moved view, distinct from the host view IDs.
    pub report: MoveReport,
    /// Published source, including any retained empty root.
    pub source: DockPublishedSource,
    /// Published destination containing the moved view.
    pub target: ViewMountPin,
}

impl GpuiDriver {
    /// Finish a staged ordinary-view relocation in a driver turn, after
    /// [`DockRelocator::ready`]. Both roots are staged privately; neither is
    /// published until the model commits. A fresh target inherits the source
    /// style. Empty sources stay open for caller-owned close policy.
    ///
    /// Supply the same monotonic clock as [`DockRelocator::expire`]. Keep
    /// forwarding lifecycle events, and release borrows before the next
    /// driver turn. `done` reports publication, not an OS paint. A busy
    /// coordinator or a not-ready target may be retried with the same receipt.
    pub fn queue_dock_commit(
        &self,
        coordinator: Rc<RefCell<DockRelocator>>,
        receipt: DockMountReceipt,
        now: impl FnMut() -> Duration + 'static,
        done: impl FnOnce(Result<MoveReport, DockRelocationError>) + 'static,
    ) {
        let commit: super::ViewCommit = Box::new(move |driver, cx| {
            let op = receipt.operation();
            let result = coordinator
                .try_borrow_mut()
                .map_err(|_| DockRelocationError::Busy)
                .and_then(|mut coordinator| {
                    coordinator.commit(&mut driver.clone(), receipt, now, |hosts| {
                        stage_pair(driver, cx, op, hosts)
                    })
                });
            done(result.map(|(report, pair)| publish_pair(driver, cx, op, pair, report).report));
        });
        self.inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(commit));
    }
    /// Stage and atomically publish a pair prepared by a consumer-owned
    /// workspace. The authority callback is invoked only after both
    /// adapter roots are privately staged and the endpoint stamps still
    /// match. It must synchronously perform the opaque model permit,
    /// without reentering the driver or publishing UI itself.
    ///
    /// Publication is the same infallible root/routing exchange as the
    /// owned coordinator. The result is not an OS paint receipt. A
    /// confirmed abort may request ordinary retirement of an empty
    /// provisional target; cleanup failure remains explicit.
    pub fn queue_external_dock_commit(
        &self,
        mount: DockExternalMount,
        now: impl FnMut() -> Duration + 'static,
        authority: impl FnMut(
            DockExternalAuthority,
        ) -> Result<DockExternalDecision, DockRelocationError>
        + 'static,
        done: impl FnOnce(Result<MoveReport, DockExternalFailure>) + 'static,
    ) {
        self.queue_external_dock_commit_with_receipt(mount, now, authority, move |result| {
            done(result.map(|pair| pair.report));
        });
    }

    /// Like [`Self::queue_external_dock_commit`], returning both installed
    /// identities after the routing and root swaps in the same driver turn.
    /// `authority` is synchronous and model-only. Use `done` only to record
    /// the result and retire old pins; neither callback may reenter the driver.
    /// Success does not imply OS paint or input delivery.
    pub fn queue_external_dock_commit_with_receipt(
        &self,
        mount: DockExternalMount,
        now: impl FnMut() -> Duration + 'static,
        authority: impl FnMut(
            DockExternalAuthority,
        ) -> Result<DockExternalDecision, DockRelocationError>
        + 'static,
        done: impl FnOnce(Result<DockPublishedPair, DockExternalFailure>) + 'static,
    ) {
        let commit: super::ViewCommit = Box::new(move |driver, cx| {
            let op = mount.receipt().operation();
            let endpoints = mount.endpoints();
            let published = mount.published_specs().map(Option::<&ViewSpec>::cloned);
            let result = mount.finish(
                now,
                |hosts| {
                    validate_endpoints(driver, cx, op, endpoints, &published)?;
                    let pair = stage_pair(driver, cx, op, hosts)?;
                    validate_endpoints(driver, cx, op, endpoints, &published)?;
                    Ok(pair)
                },
                authority,
            );
            match result {
                Ok((report, pair)) => done(Ok(publish_pair(driver, cx, op, pair, report))),
                Err(mut failure) => {
                    if let Some(window) = failure.cleanup_window()
                        && driver.windows().contains(&window)
                        && let Err(error) = driver.clone().destroy_window(window)
                    {
                        failure.cleanup_error = Some(error);
                    }
                    done(Err(failure));
                }
            }
        });
        self.inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(commit));
    }
}

fn validate_endpoints(
    driver: &GpuiDriver,
    cx: &App,
    op: DockOperation,
    expected: [Option<DockHostStamp>; 2],
    published: &[Option<ViewSpec>; 2],
) -> Result<(), UiError> {
    let inner = driver.inner.borrow();
    for ((id, expected), spec) in [op.source(), op.target()]
        .into_iter()
        .zip(expected)
        .zip(published)
    {
        let unavailable = || UiError::host(format!("dock endpoint {id} unavailable"));
        let slot = inner.windows.get(&id).ok_or_else(unavailable)?;
        if !slot.ready
            || cancelled(&inner, id)
            || slot.close.pending
            || slot.close.approved
            || inner
                .ops
                .iter()
                .any(|op| matches!(op, Op::UpdateView { id: pending, .. } if id == *pending))
        {
            return Err(unavailable());
        }
        let observed = slot.view.as_ref().map(|view| {
            let host = view.read(cx).host();
            DockHostStamp {
                epoch: host.attach_epoch(),
                generation: host.generation(),
            }
        });
        if observed != expected
            || spec.as_ref().is_some_and(|expected| {
                slot.view
                    .as_ref()
                    .and_then(|view| view.read(cx).host().spec())
                    != Some(expected)
            })
        {
            return Err(UiError::host(format!("dock endpoint {id} mount changed")));
        }
    }
    Ok(())
}

fn stage_pair(
    driver: &GpuiDriver,
    cx: &mut App,
    op: DockOperation,
    [source, target]: [ViewHost; 2],
) -> Result<[Staged; 2], UiError> {
    let first = stage(driver, cx, op.source(), source, None)?;
    let second = stage(driver, cx, op.target(), target, Some(&first.view))?;
    Ok([first, second])
}

/// Both slots and root entities have been retained by private staging in
/// this driver turn. Driver operations are queued, not drained during
/// the model-only authority callback. There is no fallible mount work
/// or second model operation after commit.
fn publish_pair(
    driver: &GpuiDriver,
    cx: &mut App,
    op: DockOperation,
    pair: [Staged; 2],
    report: MoveReport,
) -> DockPublishedPair {
    #[cfg(windows)]
    driver.inner.borrow().dock.clear_pinned_display(op.target());
    driver.inner.borrow().dock.cancel();
    {
        let mut inner = driver.inner.borrow_mut();
        assert!(
            pair.iter()
                .all(|stage| inner.windows.contains_key(&stage.id)),
            "private staged dock slots must survive the model-only commit in this turn"
        );
        // Publish both routing entries before notifying either root.
        for stage in &pair {
            let slot = inner.windows.get_mut(&stage.id).expect("staged slot");
            slot.component_bounds = Some(stage.bounds.clone());
            slot.view = Some(stage.view.clone());
        }
    }
    for stage in &pair {
        stage.root.update(cx, |root, _| {
            root.content = stage.view.clone().into();
        });
    }
    // Both root contents are swapped before either root is notified.
    for stage in &pair {
        stage.root.update(cx, |_, cx| cx.notify());
    }
    let [source, target] = pair;
    let pin = |stage: &Staged| {
        let host = stage.view.read(cx).host();
        ViewMountPin::new(
            stage.id,
            host.view_id(),
            host.attach_epoch(),
            host.generation(),
        )
    };
    DockPublishedPair {
        operation: op,
        report,
        source: if source.view.read(cx).host().spec().is_some() {
            DockPublishedSource::Occupied(pin(&source))
        } else {
            DockPublishedSource::Empty(Some(pin(&source)))
        },
        target: pin(&target),
    }
}

struct Staged {
    id: WindowId,
    root: Entity<AppRoot>,
    view: Entity<RvfView>,
    bounds: ComponentBounds,
}

fn stage(
    driver: &GpuiDriver,
    cx: &mut App,
    id: WindowId,
    host: ViewHost,
    fallback: Option<&Entity<RvfView>>,
) -> Result<Staged, UiError> {
    let unavailable = || UiError::host(format!("dock endpoint {id} unavailable"));
    let (handle, root, previous, inbox) = {
        let inner = driver.inner.borrow();
        let slot = inner.windows.get(&id).ok_or_else(unavailable)?;
        if !slot.ready
            || cancelled(&inner, id)
            || slot.close.approved
            || inner
                .ops
                .iter()
                .any(|op| matches!(op, Op::UpdateView { id: pending, .. } if id == *pending))
        {
            return Err(unavailable());
        }
        if !slot.surface_bindings.borrow().is_empty()
            || slot
                .view
                .as_ref()
                .is_some_and(|view| view.read(cx).host().has_native_slot())
        {
            return Err(UiError::unsupported(
                "native_surface_slot",
                "ordinary dock move",
            ));
        }
        (
            slot.handle.ok_or_else(unavailable)?,
            slot.root.clone().ok_or_else(unavailable)?,
            slot.view
                .clone()
                .or_else(|| fallback.cloned())
                .ok_or_else(unavailable)?,
            slot.inbox.clone(),
        )
    };
    #[cfg(windows)]
    if let Some(pin) = driver.inner.borrow().dock.pinned_display(id) {
        let raw = driver
            .inner
            .borrow()
            .windows
            .get(&id)
            .and_then(|slot| slot.raw_parent);
        if !pin.matches_window(cx, raw) {
            return Err(UiError::host("dock display or measured placement changed"));
        }
    }
    handle
        .update(cx, |_, window, cx| {
            let (view, bounds) = mount_view(
                &driver.inner,
                driver,
                id,
                ViewContent::Fixed(ViewMount { host, theme: None }),
                inbox,
                window,
                cx,
            );
            view.update(cx, |view, cx| {
                view.inherit_dock_style(&previous, window, cx);
            });
            Staged {
                id,
                root,
                view,
                bounds,
            }
        })
        .map_err(|_| unavailable())
}
