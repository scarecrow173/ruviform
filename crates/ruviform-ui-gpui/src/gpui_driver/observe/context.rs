//! Keep the same mounted application for simulated input, time and pixels.
//! GPUI 0.3 makes `TestAppContext::build_with_platform` private. Its public
//! `HeadlessAppContext` has the same platform/dispatcher with a real render
//! factory and font system, so only the small set of observer operations
//! that need this distinction live here.
use super::GpuiDriver;
#[cfg(feature = "gpui-offscreen-test")]
use super::{drain, flush_events};
use gpui::{AnyView, AnyWindowHandle, App, AppContext, TestAppContext, Window};
use ruviform_ui::{DriverEvent, WindowDriver};

pub(super) enum ObserverContext {
    Simulated(TestAppContext),
    #[cfg(feature = "gpui-offscreen-test")]
    Framebuffer(gpui::HeadlessAppContext),
}

impl ObserverContext {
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
