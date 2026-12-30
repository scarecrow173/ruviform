//! App-thread local dialogs bound to the logical origin mount.

use std::future::Future;
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, PathPromptOptions, PromptButton, PromptLevel};
use ruviform_ui::WindowId;
use ruviform_ui::dialog::{
    ConfirmationDialogAnswer, ConfirmationDialogRequest, LocalDialogError, PathDialogAnswer,
    PathDialogRequest,
};

use super::view_update::close_in_progress;
use super::{GpuiDriver, Op, ViewMountPin, ViewUpdateError};

pub(super) struct ActiveLocalDialog {
    token: Rc<()>,
    pin: ViewMountPin,
    retired: Option<LocalDialogError>,
}

impl ActiveLocalDialog {
    pub(super) fn retire(&mut self, window: WindowId, reason: LocalDialogError) {
        if self.pin.window == window {
            self.retired.get_or_insert(reason);
        }
    }
}

impl GpuiDriver {
    /// Queue one local path chooser on the owning application thread.
    ///
    /// The pin binds the **logical result owner** only. The platform chooses
    /// native parenting, which may be application-global. The paths are not
    /// opened or canonicalized. This callback is not a serialized event.
    /// Non-RT only; call from the owning UI thread.
    ///
    /// A successfully queued request calls back once if its completion is
    /// drained before shutdown. The queued or active request owns the dialog
    /// slot until its platform receiver resolves. Losing the mount invalidates
    /// its result, but need not forcibly dismiss the OS dialog.
    ///
    /// # Errors
    /// Returns `Busy` or `DriverStopped` at enqueue. The callback reports invalid
    /// ownership, backend errors, or a result from the live mount.
    pub fn queue_open_paths(
        &self,
        pin: ViewMountPin,
        request: PathDialogRequest,
        done: impl FnOnce(Result<PathDialogAnswer, LocalDialogError>) + 'static,
    ) -> Result<(), LocalDialogError> {
        self.queue_local_dialog(
            pin,
            move |_, cx| {
                let chooser = cx.prompt_for_paths(PathPromptOptions {
                    files: request != PathDialogRequest::Directory,
                    directories: request == PathDialogRequest::Directory,
                    multiple: request == PathDialogRequest::Files,
                    prompt: None,
                    starting_directory: None,
                });
                Ok(async move {
                    let response = chooser
                        .await
                        .map_err(|_| LocalDialogError::Backend)?
                        .map_err(|_| LocalDialogError::Backend)?;
                    request.normalize(response)
                })
            },
            done,
        )
    }

    /// Ask for a distinct local confirmation on the pinned window.
    ///
    /// The first, passive button is Cancel. Only the specific affirmative
    /// index yields Confirmed. This has the same lifetime, ownership
    /// and non-RT contract as the path chooser.
    ///
    /// # Errors
    /// Returns `Busy` or `DriverStopped` at enqueue. The callback reports invalid
    /// ownership, backend errors, or a result from the live mount.
    pub fn queue_confirmation(
        &self,
        pin: ViewMountPin,
        request: ConfirmationDialogRequest,
        done: impl FnOnce(Result<ConfirmationDialogAnswer, LocalDialogError>) + 'static,
    ) -> Result<(), LocalDialogError> {
        self.queue_local_dialog(
            pin,
            move |handle, cx| {
                let buttons = [
                    PromptButton::cancel(request.cancel_label().to_owned()),
                    PromptButton::ok(request.approve_label().to_owned()),
                ];
                let answer = handle
                    .update(cx, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            request.title(),
                            (!request.detail().is_empty()).then_some(request.detail()),
                            &buttons,
                            cx,
                        )
                    })
                    .map_err(|_| LocalDialogError::WindowUnavailable)?;
                Ok(async move {
                    match answer.await {
                        Ok(0) => Ok(ConfirmationDialogAnswer::Cancelled),
                        Ok(1) => Ok(ConfirmationDialogAnswer::Confirmed),
                        _ => Err(LocalDialogError::Backend),
                    }
                })
            },
            done,
        )
    }

    fn queue_local_dialog<T, F>(
        &self,
        pin: ViewMountPin,
        start: impl FnOnce(AnyWindowHandle, &mut App) -> Result<F, LocalDialogError> + 'static,
        done: impl FnOnce(Result<T, LocalDialogError>) + 'static,
    ) -> Result<(), LocalDialogError>
    where
        T: 'static,
        F: Future<Output = Result<T, LocalDialogError>> + 'static,
    {
        let mut inner = self.inner.borrow_mut();
        if inner.exited {
            return Err(LocalDialogError::DriverStopped);
        }
        if inner.active_local_dialog.is_some() {
            return Err(LocalDialogError::Busy);
        }
        let token = Rc::new(());
        // Capture an already requested close before a later veto can clear
        // the WindowDriver state. Veto leaves the window, not this approval.
        let retired =
            close_in_progress(&inner, pin.window).then_some(LocalDialogError::WindowClosing);
        inner.active_local_dialog = Some(ActiveLocalDialog {
            token: Rc::clone(&token),
            pin,
            retired,
        });
        inner
            .ops
            .push_back(Op::CommitViews(Box::new(move |driver, cx| {
                let work = driver
                    .current_dialog_handle(&token, cx)
                    .and_then(|handle| start(handle, cx));
                match work {
                    Ok(future) => {
                        let inner = Rc::downgrade(&driver.inner);
                        cx.spawn(async move |_: &mut gpui::AsyncApp| {
                            let reply = future.await;
                            let Some(inner) = inner.upgrade() else { return };
                            inner.borrow_mut().ops.push_back(Op::CommitViews(Box::new(
                                move |driver, cx| {
                                    let result = driver.finish_dialog(&token, cx, reply);
                                    done(result);
                                },
                            )));
                        })
                        .detach();
                    }
                    Err(error) => {
                        let result = driver.finish_dialog(&token, cx, Err(error));
                        done(result);
                    }
                }
            })));
        Ok(())
    }

    fn current_dialog_handle(
        &self,
        token: &Rc<()>,
        cx: &App,
    ) -> Result<AnyWindowHandle, LocalDialogError> {
        let (pin, retired) = {
            let inner = self.inner.borrow();
            let active = inner
                .active_local_dialog
                .as_ref()
                .filter(|active| Rc::ptr_eq(&active.token, token))
                .ok_or(LocalDialogError::MountMismatch)?;
            (active.pin, active.retired)
        };
        if let Some(error) = retired {
            return Err(error);
        }
        self.pinned_view(pin, cx)
            .map(|(handle, _)| handle)
            .map_err(|error| mount_error(&error))
    }

    fn finish_dialog<T>(
        &self,
        token: &Rc<()>,
        cx: &App,
        reply: Result<T, LocalDialogError>,
    ) -> Result<T, LocalDialogError> {
        // Recheck even positive platform replies. Releasing a slot can
        // neither resume a retired approval nor touch a newer lease.
        let live = self.current_dialog_handle(token, cx);
        let mut inner = self.inner.borrow_mut();
        if inner
            .active_local_dialog
            .as_ref()
            .is_some_and(|active| Rc::ptr_eq(&active.token, token))
        {
            inner.active_local_dialog = None;
        }
        live.and(reply)
    }
}

fn mount_error(error: &ViewUpdateError) -> LocalDialogError {
    match error {
        ViewUpdateError::DriverStopped => LocalDialogError::DriverStopped,
        ViewUpdateError::WindowUnavailable => LocalDialogError::WindowUnavailable,
        ViewUpdateError::WindowClosing => LocalDialogError::WindowClosing,
        ViewUpdateError::ViewNotMounted => LocalDialogError::ViewNotMounted,
        ViewUpdateError::MountMismatch => LocalDialogError::MountMismatch,
        // pinned_view never updates a spec.
        _ => LocalDialogError::Backend,
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests;
