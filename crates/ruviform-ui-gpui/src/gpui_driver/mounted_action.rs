//! Opt-in structured delivery of action intents from one live mounted view.

use std::rc::Rc;

use gpui::App;
use ruviform_ui::behavior::{CommandId, CommandIntent, LogicalTarget};
use ruviform_ui::{UiError, WindowId};

use super::view_update::close_in_progress;
use super::{GpuiDriver, IntentSink, Op, ViewMountPin, cancelled};
use crate::render::ViewIntent;

/// One host-minted action, checked against its original live mount at
/// delivery. It is not evidence of physical input, user consent or domain
/// authorization. Operations that continue asynchronously must do their own
/// state/lifetime validation and report their actual results.
pub struct MountedAction {
    pin: ViewMountPin,
    command_id: CommandId,
    intent: CommandIntent,
    expect_receipt: bool,
}

impl MountedAction {
    /// Original host identity and actual driver window, verified at delivery.
    #[must_use]
    pub const fn pin(&self) -> ViewMountPin {
        self.pin
    }

    /// Original command correlation, not a capability.
    #[must_use]
    pub fn command_id(&self) -> &str {
        &self.command_id
    }

    /// Whether the host expects a corresponding binding receipt.
    #[must_use]
    pub const fn expects_receipt(&self) -> bool {
        self.expect_receipt
    }

    /// Take the original structured action, without rebuilding parameters.
    #[must_use]
    pub fn into_intent(self) -> CommandIntent {
        self.intent
    }
}

pub(super) struct Binding {
    target: LogicalTarget,
    receiver: Rc<dyn Fn(MountedAction)>,
}

impl GpuiDriver {
    /// Route host-minted actions for one exact target on this window to
    /// typed local code instead of the raw Action event. Install once, after
    /// reserving a normal window and before the backend creates its mounted
    /// view. Other targets, gestures and raw [`IntentSink::send`] are unchanged.
    /// Host popups retain the legacy owner-forwarded Action route only.
    ///
    /// Matching intents are not echoed into the raw stream, even if they
    /// have been retired at delivery. The callback runs on the UI thread
    /// after driver and view borrows end, at most once per live action.
    /// It is not a request acknowledgement or a device input attestation.
    ///
    /// # Errors
    /// Empty target, stopped driver, unknown/retired/closing window, late
    /// or duplicate registration, or a host popup backend window.
    /// Registration grants no authorization.
    pub fn bind_mounted_action_target(
        &mut self,
        window: WindowId,
        target: LogicalTarget,
        handler: impl Fn(MountedAction) + 'static,
    ) -> Result<(), UiError> {
        let mut inner = self.inner.borrow_mut();
        if target.is_empty() || cancelled(&inner, window) || close_in_progress(&inner, window) {
            return Err(UiError::host("mounted action target cannot be bound"));
        }
        let slot = inner
            .windows
            .get_mut(&window)
            .ok_or_else(|| UiError::host("mounted action window is unknown"))?;
        if slot.popup.is_some() {
            return Err(UiError::unsupported(
                "mounted_action",
                "host popup actions use the legacy owner route only",
            ));
        }
        if slot.mounted_action.is_some() {
            return Err(UiError::host("mounted action target already bound"));
        }
        if slot.ready || slot.handle.is_some() || slot.view.is_some() {
            return Err(UiError::host(
                "bind mounted actions before the window is created",
            ));
        }
        slot.mounted_action = Some(Binding {
            target,
            receiver: Rc::new(handler),
        });
        Ok(())
    }

    fn deliver_mounted_action(&self, window: WindowId, event: ViewIntent, cx: &App) {
        let (Some(origin), Ok((_, view))) = (event.origin, self.ready_view_slot(window)) else {
            return;
        };
        if !origin.matches(view.read(cx).host()) {
            return;
        }
        let receiver = self
            .inner
            .borrow()
            .windows
            .get(&window)
            .and_then(|slot| slot.mounted_action.as_ref())
            .filter(|binding| {
                matches!(&event.intent, CommandIntent::Action { target, .. }
                if target == &binding.target)
            })
            .map(|binding| Rc::clone(&binding.receiver));
        if let Some(receiver) = receiver {
            receiver(MountedAction {
                pin: ViewMountPin::new(
                    window,
                    origin.view(),
                    origin.attach_epoch(),
                    origin.generation(),
                ),
                command_id: event.command_id,
                intent: event.intent,
                expect_receipt: event.expect_receipt,
            });
        }
    }
}

impl IntentSink {
    pub(crate) fn send_view_intent(&self, event: ViewIntent) {
        let Some(window) = self.mounted_window else {
            self.send(event.into_wire());
            return;
        };
        let mut inner = self.inner.borrow_mut();
        let scoped = inner
            .windows
            .get(&window)
            .and_then(|slot| slot.mounted_action.as_ref())
            .is_some_and(|binding| {
                matches!(&event.intent, CommandIntent::Action { target, .. }
                if target == &binding.target)
            });
        if scoped {
            if event.origin.is_some()
                && !cancelled(&inner, window)
                && !close_in_progress(&inner, window)
            {
                inner
                    .ops
                    .push_back(Op::CommitViews(Box::new(move |driver, cx| {
                        driver.deliver_mounted_action(window, event, cx);
                    })));
            }
            return;
        }
        drop(inner);
        self.send(event.into_wire());
    }
}

#[cfg(all(test, feature = "gpui-test"))]
#[path = "mounted_action_tests.rs"]
mod tests;
