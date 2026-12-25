//! Keep the same mounted application for simulated input, time and pixels.
//! Only the framebuffer session has a renderer, and only the simulated
//! session exposes dialog responders.
use super::GpuiDriver;
use gpui::{AnyView, AnyWindowHandle, App, AppContext, TestAppContext, Window};
use ruviform_ui::dialog::LocalDialogError;
use ruviform_ui::{DriverEvent, WindowDriver};

pub(super) enum ObserverContext {
    Simulated(TestAppContext),
    #[cfg(feature = "gpui-offscreen-test")]
    Framebuffer(TestAppContext),
}

impl ObserverContext {
    #[cfg_attr(
        not(feature = "gpui-offscreen-test"),
        expect(
            clippy::unnecessary_wraps,
            reason = "the framebuffer variant's typed refusal exists only with gpui-offscreen-test"
        )
    )]
    fn simulated_dialog_context(&self) -> Result<&TestAppContext, LocalDialogError> {
        match self {
            Self::Simulated(cx) => Ok(cx),
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(_) => Err(LocalDialogError::Unsupported),
        }
    }

    pub(super) fn context(&self) -> &TestAppContext {
        match self {
            Self::Simulated(cx) => cx,
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(cx) => cx,
        }
    }

    fn context_mut(&mut self) -> &mut TestAppContext {
        match self {
            Self::Simulated(cx) => cx,
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(cx) => cx,
        }
    }

    pub(super) fn update<R>(&self, f: impl FnOnce(&mut App) -> R) -> R {
        self.context().update(f)
    }

    pub(super) fn read<R>(&self, f: impl FnOnce(&App) -> R) -> R {
        self.context().read(f)
    }

    pub(super) fn update_window<R>(
        &mut self,
        handle: AnyWindowHandle,
        f: impl FnOnce(AnyView, &mut Window, &mut App) -> R,
    ) -> gpui::Result<R> {
        self.context_mut().update_window(handle, f)
    }

    pub(super) fn settle_turn(
        &mut self,
        driver: &GpuiDriver,
        on_event: impl FnMut(DriverEvent, &mut dyn WindowDriver) + 'static,
    ) {
        driver.settle_turn(self.context_mut(), on_event);
    }
}

impl super::GpuiObserver {
    /// Respond to the pending path chooser on this observer's simulated GPUI platform.
    /// `None` dismisses the chooser. Returns `false` if no chooser is waiting:
    /// no answer is buffered for a later prompt. Settle again to deliver the
    /// driver's checked callback; this call neither opens a path nor approves it.
    ///
    /// # Errors
    /// A framebuffer session has no simulated dialog responder.
    ///
    /// # Panics
    /// Like the GPUI test platform, rejects a test fixture that supplies multiple
    /// paths to a single-selection chooser.
    pub fn simulate_local_path_reply(
        &self,
        paths: Option<Vec<std::path::PathBuf>>,
    ) -> Result<bool, LocalDialogError> {
        let cx = self.cx.simulated_dialog_context()?;
        if !cx.platform().did_prompt_for_paths() {
            return Ok(false);
        }
        cx.platform().simulate_path_prompt_response(|_| paths);
        Ok(true)
    }

    /// Click a named button on this observer's pending simulated confirmation.
    /// A missing prompt returns `false`; the click is never saved for later.
    /// The driver's callback still checks its original mount on a later turn.
    ///
    /// # Errors
    /// A framebuffer session has no simulated dialog responder.
    ///
    /// # Panics
    /// GPUI fails the test if the fixture names a button not present on the dialog.
    #[track_caller]
    pub fn simulate_local_confirmation_button(
        &self,
        caption: &str,
    ) -> Result<bool, LocalDialogError> {
        let cx = self.cx.simulated_dialog_context()?;
        if !cx.platform().has_pending_prompt() {
            return Ok(false);
        }
        cx.platform().simulate_prompt_answer(caption);
        Ok(true)
    }
}
