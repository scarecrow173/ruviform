//! Acknowledged replacements of an already-mounted view.

use std::error::Error;
use std::fmt::{self, Display, Formatter};

use gpui::{AnyWindowHandle, App, Entity};
use ruviform_ui::view::{AttachEpoch, ViewError, ViewSpec};
use ruviform_ui::{ViewInstanceId, WindowId};

use super::{GpuiDriver, Inner, Op, cancelled};

/// The identity of one mounted view in a driver session.
///
/// Capture the view identity, attach epoch and generation from the host
/// after mounting its spec, then bind them to the reserved window. Do not
/// substitute an application revision for the host's generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewMountPin {
    /// The driver window that hosts the view.
    pub window: WindowId,
    /// The logical view identity.
    pub view: ViewInstanceId,
    /// The current incarnation of the logical view.
    pub attach_epoch: AttachEpoch,
    /// The current mount generation. Detaching invalidates older pins.
    pub generation: u64,
}

impl ViewMountPin {
    /// Bind a mounted host's captured identity to its window.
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

/// Why a drained view update could not be applied.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ViewUpdateError {
    /// The driver has stopped, but drained this request.
    DriverStopped,
    /// The window is missing, destroyed, or scheduled for destruction.
    WindowUnavailable,
    /// The window has a queued or unresolved close request.
    WindowClosing,
    /// The window is not ready or does not have a mounted spec.
    ViewNotMounted,
    /// The current view identity, attach epoch, or generation differs.
    MountMismatch,
    /// The mounted view rejected the spec without replacing its tree.
    Rejected(ViewError),
}

impl Display for ViewUpdateError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::DriverStopped => f.write_str("the UI driver has stopped"),
            Self::WindowUnavailable => f.write_str("the window is unavailable"),
            Self::WindowClosing => f.write_str("the window is closing"),
            Self::ViewNotMounted => f.write_str("the window has no ready mounted view"),
            Self::MountMismatch => f.write_str("the mounted view no longer matches the pin"),
            Self::Rejected(error) => write!(f, "the view rejected the update: {error}"),
        }
    }
}

impl Error for ViewUpdateError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Rejected(error) => Some(error),
            _ => None,
        }
    }
}

impl GpuiDriver {
    /// Queue a replacement spec for an already-mounted view.
    ///
    /// Unlike [`Self::update_view`], this operation checks the pinned mount
    /// in the applying turn and reports the actual outcome. It never waits
    /// for another mount or retargets a request. The update does not change
    /// the view's appearance policy.
    ///
    /// Each request that is drained calls `done` exactly once, on the UI
    /// thread after driver and view borrows have ended, not during enqueue.
    /// The callback can enqueue another request behind existing work; the
    /// new work can run in the same drain. If the event loop stops before
    /// draining the request, notification is not guaranteed. Success means
    /// the view accepted the spec and requested a repaint, not that a
    /// frame was presented.
    ///
    /// **RT contract:** non-RT only, on the UI thread.
    pub fn queue_view_update(
        &self,
        pin: ViewMountPin,
        spec: ViewSpec,
        done: impl FnOnce(Result<(), ViewUpdateError>) + 'static,
    ) {
        self.inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(Box::new(move |driver, cx| {
                let result = driver.apply_view_update(pin, spec, cx);
                done(result);
            })));
    }

    fn apply_view_update(
        &self,
        pin: ViewMountPin,
        spec: ViewSpec,
        cx: &mut App,
    ) -> Result<(), ViewUpdateError> {
        let (_, view) = self.pinned_view(pin, cx)?;
        view.update(cx, |view, cx| {
            view.update_spec(spec, cx)
                .map_err(ViewUpdateError::Rejected)
        })
    }

    pub(super) fn pinned_view(
        &self,
        pin: ViewMountPin,
        cx: &App,
    ) -> Result<(AnyWindowHandle, Entity<crate::render::RvfView>), ViewUpdateError> {
        let (handle, view) = self.ready_view_slot(pin.window)?;
        let host = view.read(cx).host();
        if host.spec().is_none() {
            return Err(ViewUpdateError::ViewNotMounted);
        }
        if (host.view_id(), host.attach_epoch(), host.generation())
            != (pin.view, pin.attach_epoch, pin.generation)
        {
            return Err(ViewUpdateError::MountMismatch);
        }
        Ok((handle, view))
    }

    // Shared driver lifecycle checks; each caller validates its own origin/pin.
    pub(super) fn ready_view_slot(
        &self,
        window: WindowId,
    ) -> Result<(AnyWindowHandle, Entity<crate::render::RvfView>), ViewUpdateError> {
        let inner = self.inner.borrow();
        if inner.exited {
            return Err(ViewUpdateError::DriverStopped);
        }
        if cancelled(&inner, window) {
            return Err(ViewUpdateError::WindowUnavailable);
        }
        let slot = inner
            .windows
            .get(&window)
            .ok_or(ViewUpdateError::WindowUnavailable)?;
        if close_in_progress(&inner, window) {
            return Err(ViewUpdateError::WindowClosing);
        }
        if !slot.ready {
            return Err(ViewUpdateError::ViewNotMounted);
        }
        Ok((
            slot.handle.ok_or(ViewUpdateError::ViewNotMounted)?,
            slot.view.clone().ok_or(ViewUpdateError::ViewNotMounted)?,
        ))
    }
}

pub(super) fn close_in_progress(inner: &Inner, window: WindowId) -> bool {
    inner
        .windows
        .get(&window)
        .is_some_and(|slot| slot.close.pending || slot.close.approved)
        || inner
            .ops
            .iter()
            .any(|op| matches!(op, Op::RequestClose { id } if *id == window))
}

#[cfg(all(test, feature = "gpui-test"))]
#[path = "view_update_tests.rs"]
mod tests;
