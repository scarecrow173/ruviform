//! Keep the same mounted application for simulated input, time and pixels.
//! GPUI 0.3 makes `TestAppContext::build_with_platform` private. Its public
//! `HeadlessAppContext` has the same platform/dispatcher with a real render
//! factory and font system, so only the small set of observer operations
//! that need this distinction live here.
use super::GpuiDriver;
#[cfg(feature = "gpui-offscreen-test")]
use super::{drain, flush_events};
use gpui::{AnyView, AnyWindowHandle, App, AppContext, TestAppContext, Window};
use ruviform_ui::dialog::LocalDialogError;
use ruviform_ui::{DriverEvent, WindowDriver};

pub(super) enum ObserverContext {
    Simulated(TestAppContext),
    #[cfg(feature = "gpui-offscreen-test")]
    Framebuffer(gpui::HeadlessAppContext),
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

    pub(super) fn update<R>(&self, f: impl FnOnce(&mut App) -> R) -> R {
        match self {
            Self::Simulated(cx) => cx.update(f),
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(cx) => f(&mut cx.app.borrow_mut()),
        }
    }

    pub(super) fn read<R>(&self, f: impl FnOnce(&App) -> R) -> R {
        match self {
            Self::Simulated(cx) => cx.read(f),
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(cx) => f(&cx.app.borrow()),
        }
    }

    pub(super) fn update_window<R>(
        &mut self,
        handle: AnyWindowHandle,
        f: impl FnOnce(AnyView, &mut Window, &mut App) -> R,
    ) -> gpui::Result<R> {
        match self {
            Self::Simulated(cx) => cx.update_window(handle, f),
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(cx) => cx.update_window(handle, f),
        }
    }

    pub(super) fn settle_turn(
        &mut self,
        driver: &GpuiDriver,
        on_event: impl FnMut(DriverEvent, &mut dyn WindowDriver) + 'static,
    ) {
        match self {
            Self::Simulated(cx) => driver.settle_turn(cx, on_event),
            #[cfg(feature = "gpui-offscreen-test")]
            Self::Framebuffer(cx) => {
                driver.inner.borrow_mut().handler = Some(Box::new(on_event));
                cx.update(|app| drain(&driver.inner, driver, app));
                cx.run_until_parked();
                cx.update(|app| drain(&driver.inner, driver, app));
                flush_events(&driver.inner, driver);
            }
        }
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
        if !cx.did_prompt_for_paths() {
            return Ok(false);
        }
        cx.simulate_path_prompt_response(|_| paths);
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
        if !cx.has_pending_prompt() {
            return Ok(false);
        }
        cx.simulate_prompt_answer(caption);
        Ok(true)
    }
}
