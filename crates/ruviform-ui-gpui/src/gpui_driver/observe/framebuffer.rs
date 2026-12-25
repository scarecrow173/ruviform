//! Live pixels are opt-in. A renderless observer can never be upgraded by
//! opening a second test application and remounting a copy of its view.
use super::context::ObserverContext;
use super::{GpuiDriver, GpuiObserver, ViewObservation};
use crate::gpui_driver::{
    f32_u,
    offscreen::{error, valid_size},
    u32_of,
};
use crate::{OffscreenError, OffscreenFrame, PaintedComponent};
use gpui::{AnyWindowHandle, AppContext, BgraImage, TestAppContext, px, size};
use ruviform_ui::view::ComponentKey;
use ruviform_ui::{LogicalSize, WindowId};
use ruviform_ui_test::golden::RgbaImage;
use ruviform_ui_theme::ResolvedTheme;
use std::{cell::RefCell, collections::BTreeMap};

/// A synchronous readback and the state observed on that same draw.
/// Logical dimensions and scale describe a GPUI test window, not OS DPI.
/// The caller still controls the font set, GPU environment and golden revision.
#[derive(Debug)]
#[non_exhaustive]
pub struct SessionFrame {
    /// Actual production-renderer pixels.
    pub frame: OffscreenFrame,
    /// Identity, mount pins and component state.
    pub observation: ViewObservation,
    /// Paint ledger counter within this mounted view.
    pub serial: u64,
    /// Client area before the scale transform.
    pub viewport: LogicalSize,
    /// Mode of the resolved theme, or None for literal fallback colors.
    /// Not a theme digest; include the token revision in the golden key.
    pub theme_mode: Option<String>,
    components: BTreeMap<ComponentKey, PaintedComponent>,
}

impl SessionFrame {
    /// Crop the intersection of the painted bounds and this framebuffer.
    /// No second draw or lookup in a potentially newer observation.
    ///
    /// # Errors
    /// Unknown, hidden, unmeasured or fully clipped components.
    pub fn component_image(&self, key: &ComponentKey) -> Result<RgbaImage, OffscreenError> {
        let rect = self
            .components
            .get(key)
            .filter(|c| c.visible)
            .and_then(|c| c.bounds)
            .ok_or(OffscreenError::NoRegion)?
            .capture_physical;
        let pixels = &self.frame.image;
        let span = |origin: f64, extent: f64, limit: u32| {
            let end = origin + extent;
            if !origin.is_finite() || !end.is_finite() || extent <= 0.0 {
                return Err(OffscreenError::NoRegion);
            }
            // Finite and clamped before converting to row offsets.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (a, b) = (
                origin.floor().clamp(0.0, f64::from(limit)) as u32,
                end.ceil().clamp(0.0, f64::from(limit)) as u32,
            );
            if a < b {
                Ok((a, b))
            } else {
                Err(OffscreenError::NoRegion)
            }
        };
        let (x0, x1) = span(rect.x, rect.width, pixels.width())?;
        let (y0, y1) = span(rect.y, rect.height, pixels.height())?;
        let mut crop = Vec::new();
        for y in y0..y1 {
            let row = y as usize * pixels.width() as usize * 4;
            crop.extend_from_slice(&pixels.pixels()[row + x0 as usize * 4..row + x1 as usize * 4]);
        }
        RgbaImage::new(x1 - x0, y1 - y0, crop).map_err(error)
    }
}

impl GpuiObserver {
    /// Start the normal observation session on GPUI's in-memory platform,
    /// using a production renderer per window, not per screenshot. The test
    /// platform starts at 2x. Configure an explicit scale before input if
    /// necessary. Create, use and drop this session on one thread. On macOS
    /// this must be the process main thread for GPUI's text system.
    ///
    /// # Errors
    /// Unsupported when no renderer is provided, Backend on device failure
    /// or when called off the main thread on macOS.
    pub fn offscreen() -> Result<Self, OffscreenError> {
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            return Err(error("macOS offscreen rendering requires the main thread"));
        }
        let first = gpui_platform::current_headless_renderer()
            .map_err(error)?
            .ok_or(OffscreenError::Unsupported)?;
        let first = RefCell::new(Some(first));
        let cx = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(move || match first.borrow_mut().take() {
                Some(device) => Ok(Some(device)),
                None => gpui_platform::current_headless_renderer(),
            })
            .build();
        let driver = GpuiDriver::new();
        driver.inner.borrow_mut().max_viewport = Some(crate::gpui_driver::offscreen::MAX_VIEWPORT);
        Ok(Self {
            cx: ObserverContext::Framebuffer(cx),
            driver,
            intents: std::rc::Rc::default(),
        })
    }

    pub(crate) const fn has_framebuffer(&self) -> bool {
        matches!(&self.cx, ObserverContext::Framebuffer(_))
    }

    fn ready_surface(&self, id: WindowId) -> Result<AnyWindowHandle, OffscreenError> {
        if !self.has_framebuffer() {
            return Err(OffscreenError::Unsupported);
        }
        let state = self.driver.inner.borrow();
        if !state.ops.is_empty() {
            return Err(OffscreenError::Pending);
        }
        let slot = state.windows.get(&id).ok_or(OffscreenError::Unmounted)?;
        if !slot.ready {
            return Err(OffscreenError::Pending);
        }
        slot.handle.ok_or(OffscreenError::Unmounted)
    }

    /// Change the live in-memory client size and simulated device scale.
    /// Logical dimensions are 1–2048 per side and scale is 1–2 inclusive
    /// (max 4096 device pixels per side). No interpolation of old pixels.
    ///
    /// # Errors
    /// Invalid dimensions, scale, unavailable or unsettled window.
    pub fn set_offscreen_viewport(
        &mut self,
        id: WindowId,
        viewport: LogicalSize,
        scale: f32,
    ) -> Result<(), OffscreenError> {
        if !valid_size(viewport) || !(1.0..=2.0).contains(&scale) {
            return Err(OffscreenError::InvalidViewport);
        }
        let handle = self.ready_surface(id)?;
        let ObserverContext::Framebuffer(cx) = &mut self.cx else {
            return Err(OffscreenError::Unsupported);
        };
        cx.update_window(handle, |_, win, _| {
            win.resize(size(px(f32_u(viewport.width)), px(f32_u(viewport.height))));
        })
        .map_err(error)?;
        // The pinned test platform applies both the new bounds and scale
        // through the resize callback. It never touches an OS display.
        cx.platform()
            .window(handle)
            .ok_or(OffscreenError::Unmounted)?
            .simulate_scale_factor_change(scale);
        cx.update_window(handle, |_, win, app| {
            if dimensions(win)? != (viewport, scale) {
                return Err(error("test platform did not apply requested viewport"));
            }
            win.refresh();
            win.draw(app).clear(app);
            Ok(())
        })
        .map_err(error)?
    }

    /// Change the resolved style of a fixed mount without replacing its host.
    /// A system-following mount keeps its appearance subscription and rejects.
    ///
    /// # Errors
    /// Unavailable, unsettled or appearance-following view.
    pub fn set_offscreen_theme(
        &mut self,
        id: WindowId,
        theme: &ResolvedTheme,
    ) -> Result<(), OffscreenError> {
        self.ready_surface(id)?;
        let view = self.view(id).map_err(|_| OffscreenError::Unmounted)?;
        self.cx.update(|app| {
            view.update(app, |v, cx| {
                if v.follows_appearance() {
                    return Err(error("view follows window appearance"));
                }
                v.apply_fixed_theme(theme);
                cx.notify();
                Ok(())
            })
        })
    }

    /// Draw the current live view, then read the resulting GPUI scene in
    /// the same window turn. Invoke after settling queued driver work.
    /// A capture is itself a draw: re-inspect before using a frame-bound
    /// simulated input ticket.
    ///
    /// # Errors
    /// Renderless, stale/unmounted, queued work, native surfaces or failed
    /// readback. No generated pixels or stale framebuffer on failure.
    pub fn capture_offscreen(&mut self, id: WindowId) -> Result<SessionFrame, OffscreenError> {
        let handle = self.ready_surface(id)?;
        let view = self.view(id).map_err(|_| OffscreenError::Unmounted)?;
        let (ledger, _) = self.driver.paint_store(id).map_err(error)?;
        let (frame, viewport, serial, theme_mode) = self
            .cx
            .update_window(handle, |_, win, app| {
                let host = view.read(app).host();
                if host.spec().is_none() {
                    return Err(OffscreenError::Unmounted);
                }
                if host.has_native_slot() {
                    return Err(OffscreenError::Unsupported);
                }
                let (viewport, scale) = dimensions(win)?;
                let old = ledger.borrow().frame();
                win.refresh();
                win.draw(app).clear(app);
                let serial = ledger.borrow().frame();
                if serial == old {
                    return Err(OffscreenError::Pending);
                }
                let pixels = win.render_to_image().map_err(error)?;
                let expected = (
                    u32_of((f32_u(viewport.width) * scale).round()),
                    u32_of((f32_u(viewport.height) * scale).round()),
                );
                let image = rgba_readback(pixels, expected)?;
                let frame = OffscreenFrame {
                    image,
                    scale_factor: f64::from(scale),
                };
                Ok((frame, viewport, serial, view.read(app).theme_mode.clone()))
            })
            .map_err(error)??;
        let observation = self.observe(id).ok_or(OffscreenError::Unmounted)?;
        let components = self.driver.painted_components(id).map_err(error)?;
        if !self.driver.inner.borrow().ops.is_empty()
            || ledger.borrow().frame() != serial
            || components
                .values()
                .any(|c| c.scale_factor.to_bits() != frame.scale_factor.to_bits())
        {
            return Err(OffscreenError::Pending);
        }
        Ok(SessionFrame {
            frame,
            observation,
            serial,
            viewport,
            theme_mode,
            components,
        })
    }
}

fn rgba_readback(pixels: BgraImage, expected: (u32, u32)) -> Result<RgbaImage, OffscreenError> {
    let size = pixels.size();
    if (u32::from(size.width), u32::from(size.height)) != expected {
        return Err(error("unexpected framebuffer dimensions"));
    }
    let mut bytes = pixels.into_bytes();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    RgbaImage::new(expected.0, expected.1, bytes).map_err(error)
}

fn dimensions(window: &gpui::Window) -> Result<(LogicalSize, f32), OffscreenError> {
    let vp = window.viewport_size();
    let (w, h) = (f32::from(vp.width), f32::from(vp.height));
    let size = LogicalSize::new(u32_of(w), u32_of(h));
    let scale = window.scale_factor();
    if !valid_size(size) || w.fract() != 0.0 || h.fract() != 0.0 || !(1.0..=2.0).contains(&scale) {
        return Err(OffscreenError::InvalidViewport);
    }
    Ok((size, scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readback_converts_bgra_in_pixel_order_and_checks_device_size() {
        let pixels = BgraImage::from_bgra(2, 1, vec![3, 7, 19, 255, 200, 80, 1, 255]).unwrap();
        assert!(matches!(
            rgba_readback(pixels.clone(), (1, 2)),
            Err(OffscreenError::Backend(_))
        ));
        let image = rgba_readback(pixels, (2, 1)).unwrap();
        assert_eq!(image.pixels(), &[19, 7, 3, 255, 1, 80, 200, 255]);
    }

    #[test]
    fn readback_preserves_straight_alpha_and_transparent_color() {
        let pixels = BgraImage::from_bgra(1, 2, vec![5, 17, 23, 0, 9, 50, 231, 64]).unwrap();
        let image = rgba_readback(pixels, (1, 2)).unwrap();
        assert_eq!(image.pixels(), &[23, 17, 5, 0, 231, 50, 9, 64]);
    }
}
