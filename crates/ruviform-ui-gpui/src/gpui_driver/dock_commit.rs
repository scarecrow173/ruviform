//! Publish an ordinary Dock move in one UI turn. In particular, a bare
//! `WindowDriver` reservation has a fixture root: queueing `update_view` on
//! that root would not mount anything.
use super::{AppRoot, GpuiDriver, Op, ViewContent, ViewMount, cancelled, mount_view};
use crate::painted::ComponentBounds;
use crate::render::RvfView;
use gpui::{App, Entity};
use ruviform_ui::view::ViewHost;
use ruviform_ui::{
    DockMountReceipt, DockRelocationError, DockRelocator, MoveReport, UiError, WindowId,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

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
                    coordinator.commit(&mut driver.clone(), receipt, now, |[source, target]| {
                        let first = stage(driver, cx, op.source(), source, None)?;
                        let second = stage(driver, cx, op.target(), target, Some(&first.view))?;
                        Ok([first, second])
                    })
                });
            done(result.map(|(report, pair)| {
                #[cfg(windows)]
                driver.inner.borrow().dock.clear_pinned_display(op.target());
                // Both slots were rechecked by commit after staging. Update
                // both routing entries before notifying either root, without
                // holding a driver borrow over a GPUI context update.
                driver.inner.borrow().dock.cancel();
                for (id, slot) in &mut driver.inner.borrow_mut().windows {
                    if let Some(stage) = pair.iter().find(|stage| stage.id == *id) {
                        slot.component_bounds = Some(stage.bounds.clone());
                        slot.view = Some(stage.view.clone());
                    }
                }
                for stage in pair {
                    stage.root.update(cx, |root, cx| {
                        root.content = stage.view.into();
                        cx.notify();
                    });
                }
                report
            }));
        });
        self.inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(commit));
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
