//! Live style changes for explicitly fixed views. The product owns the
//! choice of theme and persistence; the driver owns the final mount check.

use std::collections::BTreeSet;

use gpui::App;
use ruviform_ui::view::AttachEpoch;
use ruviform_ui::{UiError, ViewInstanceId, WindowId};
use ruviform_ui_theme::ResolvedTheme;

use super::{GpuiDriver, Op, cancelled};

/// A fixed mount in one driver session. Record the host fields **after**
/// mounting its spec and before handing it to the driver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedThemeTarget {
    /// Window returned by [`GpuiDriver::create_view_window`].
    pub window: WindowId,
    /// Logical identity.
    pub view: ViewInstanceId,
    /// This incarnation of the host.
    pub attach_epoch: AttachEpoch,
    /// Current mount generation; detaching invalidates an old request.
    pub generation: u64,
}

impl FixedThemeTarget {
    /// Bind the captured host identity to its reserved window.
    #[must_use]
    pub const fn new(
        window: WindowId,
        view: ViewInstanceId,
        attach_epoch: AttachEpoch,
        generation: u64,
    ) -> Self {
        Self {
            window,
            view,
            attach_epoch,
            generation,
        }
    }
}

impl GpuiDriver {
    /// Queue one resolved theme for a nonempty batch of distinct fixed
    /// windows. All pins are validated in the applying UI turn **before**
    /// any style changes. An unavailable, closing, stale, unmounted or
    /// appearance-following target rejects the whole batch.
    ///
    /// Drive the event loop to receive `done`. Success reports updated
    /// style and requested repaints, not presentation or OS paint. No
    /// view is recreated. Product request ordering remains caller-owned.
    ///
    /// **RT contract:** non-RT only — UI thread.
    pub fn queue_fixed_theme(
        &self,
        targets: Vec<FixedThemeTarget>,
        theme: ResolvedTheme,
        done: impl FnOnce(Result<(), UiError>) + 'static,
    ) {
        self.inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(Box::new(move |driver, cx| {
                done(driver.apply_fixed_theme(cx, &targets, &theme));
            })));
    }

    fn apply_fixed_theme(
        &self,
        cx: &mut App,
        targets: &[FixedThemeTarget],
        theme: &ResolvedTheme,
    ) -> Result<(), UiError> {
        if targets.is_empty() {
            return Err(UiError::host("empty theme target set"));
        }
        let mut views = Vec::with_capacity(targets.len());
        {
            let inner = self.inner.borrow();
            let mut seen = BTreeSet::new();
            for target in targets {
                let id = target.window;
                let unavailable = || UiError::host(format!("fixed theme target {id} unavailable"));
                let slot = inner.windows.get(&id).ok_or_else(unavailable)?;
                if !seen.insert(id)
                    || !slot.ready
                    || slot.handle.is_none()
                    || slot.close.pending
                    || slot.close.approved
                    || cancelled(&inner, id)
                    || inner
                        .ops
                        .iter()
                        .any(|op| matches!(op, Op::RequestClose {id: pending} if id == *pending))
                {
                    return Err(unavailable());
                }
                let view = slot.view.as_ref().ok_or_else(unavailable)?;
                let mounted = view.read(cx);
                let host = mounted.host();
                if host.spec().is_none()
                    || host.view_id() != target.view
                    || host.attach_epoch() != target.attach_epoch
                    || host.generation() != target.generation
                {
                    return Err(unavailable());
                }
                if mounted.follows_appearance() {
                    return Err(UiError::unsupported(
                        "fixed_theme",
                        "view follows window appearance",
                    ));
                }
                views.push(view.clone());
            }
        }
        // No driver borrows across GPUI updates or the consumer callback.
        // Publish every style before issuing the first notification.
        for view in &views {
            view.update(cx, |v, _| v.apply_fixed_theme(theme));
        }
        for view in views {
            view.update(cx, |_, cx| cx.notify());
        }
        Ok(())
    }
}
