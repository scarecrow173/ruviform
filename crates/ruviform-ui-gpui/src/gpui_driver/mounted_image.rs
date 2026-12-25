//! Process-local, UI-thread-only image supply. The port does not own the mount.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use gpui::{App, RenderImage};
use ruviform_ui::image::CpuImage;
use ruviform_ui::view::ComponentKey;

use super::{GpuiDriver, Op, ViewMountPin, ViewUpdateError};

/// Why a binding or a queued presentation was rejected.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ImagePortError {
    /// The pinned window/view could not be used.
    Mount(ViewUpdateError),
    /// The component is missing or is not an image slot.
    NotImageSlot,
    /// A producer is already bound to this incarnation of the slot.
    AlreadyBound,
    /// This incarnation of the component has been retired.
    Retired,
}

enum Update {
    Clear,
    Show(CpuImage),
}

pub(crate) struct FrameSlot {
    pin: ViewMountPin,
    // Only one apply op can be outstanding.
    pending: Option<Update>,
    current: Option<Arc<RenderImage>>,
}

impl FrameSlot {
    pub(crate) fn current(&self) -> Option<Arc<RenderImage>> {
        self.current.clone()
    }

    pub(crate) fn matches(&self, host: &ruviform_ui::view::ViewHost) -> bool {
        (self.pin.view, self.pin.attach_epoch, self.pin.generation)
            == (host.view_id(), host.attach_epoch(), host.generation())
    }

    pub(crate) fn retire(&mut self, cx: &mut App) {
        self.pending = None;
        if let Some(old) = self.current.take() {
            cx.drop_image(old, None);
        }
    }
}

/// Non-RT handle for one exact mounted image component. Holding this handle
/// cannot keep an old CPU frame or an atlas entry alive after unmount.
#[derive(Clone)]
pub struct MountedImagePort {
    driver: GpuiDriver,
    pin: ViewMountPin,
    slot: Weak<RefCell<FrameSlot>>,
}

impl MountedImagePort {
    /// Replace the latest pending image or queue a clear with `None`.
    /// Success acknowledges enqueue, not GPU presentation. Intermediate
    /// submissions before the next UI turn are superseded, not displayed.
    /// The driver checks the pin again in the applying turn.
    ///
    /// # Errors
    /// A retired component, or a stopped, closing or unavailable owner window.
    pub fn present(&self, frame: Option<CpuImage>) -> Result<(), ImagePortError> {
        self.driver
            .ready_view_slot(self.pin.window)
            .map_err(ImagePortError::Mount)?;
        let slot = self.slot.upgrade().ok_or(ImagePortError::Retired)?;
        if slot
            .borrow_mut()
            .pending
            .replace(frame.map_or(Update::Clear, Update::Show))
            .is_some()
        {
            return Ok(());
        }
        let weak = self.slot.clone();
        let pin = self.pin;
        self.driver
            .inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(Box::new(move |driver, cx| {
                let Some(slot) = weak.upgrade() else { return };
                let next = slot.borrow_mut().pending.take();
                let (Ok((_, view)), Some(next)) = (driver.pinned_view(pin, cx), next) else {
                    return;
                };
                view.update(cx, |_, cx| {
                    let mut slot = slot.borrow_mut();
                    slot.retire(cx);
                    slot.current = match next {
                        Update::Clear => None,
                        Update::Show(frame) => Some(render_image(&frame)),
                    };
                    cx.notify();
                });
            })));
        Ok(())
    }
}

fn render_image(frame: &CpuImage) -> Arc<RenderImage> {
    let (w, h) = frame.dimensions();
    // GPUI RenderImage takes straight-alpha BGRA bytes; image::Frame is its storage wrapper.
    let data: Vec<_> = frame
        .rows()
        .flat_map(|row| {
            row.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[r, g, b, a]| [b, g, r, a])
        })
        .collect();
    let buffer = image::RgbaImage::from_raw(w, h, data).expect("validated RGBA rows");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

/// Clip the native image primitive in destination space. Giving `paint_image`
/// an already-cropped rectangle rounds the crop to integer atlas texels,
/// discarding valid fractions (e.g. half a source row on a two-row image).
pub(crate) fn element(
    image: Arc<RenderImage>,
    fit: ruviform_ui::image::ImageFit,
) -> gpui::Canvas<()> {
    use gpui::Styled as _;
    use ruviform_ui::image::ImageFit;

    let fit = if fit == ImageFit::Cover {
        gpui::ObjectFit::Cover
    } else {
        gpui::ObjectFit::Contain
    };
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
                return;
            }
            let full = fit.get_bounds(bounds, image.size(0));
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                if let Err(error) =
                    window.paint_image(full, full, gpui::Corners::default(), image, 0, false)
                {
                    log::error!("Failed to paint mounted image: {error}");
                }
            });
        },
    )
    .size_full()
}

impl GpuiDriver {
    /// Bind a supplier to an existing image component in this driver's
    /// exact mount. The callback runs on the UI thread after driver borrows
    /// end. As with queued view updates, an undrained operation is not acknowledged.
    /// A successful port has no GPUI types or external asset resolver.
    pub fn bind_image_slot(
        &self,
        pin: ViewMountPin,
        key: ComponentKey,
        done: impl FnOnce(Result<MountedImagePort, ImagePortError>) + 'static,
    ) {
        self.inner
            .borrow_mut()
            .ops
            .push_back(Op::CommitViews(Box::new(move |driver, cx| {
                let result = driver
                    .pinned_view(pin, cx)
                    .map_err(ImagePortError::Mount)
                    .and_then(|(_, view)| {
                        view.update(cx, |view, _| {
                            if !view.host().has_image_slot(&key) {
                                return Err(ImagePortError::NotImageSlot);
                            }
                            let std::collections::btree_map::Entry::Vacant(entry) =
                                view.images.entry(key)
                            else {
                                return Err(ImagePortError::AlreadyBound);
                            };
                            let slot = entry.insert(Rc::new(RefCell::new(FrameSlot {
                                pin,
                                pending: None,
                                current: None,
                            })));
                            Ok(MountedImagePort {
                                driver: driver.clone(),
                                pin,
                                slot: Rc::downgrade(slot),
                            })
                        })
                    });
                done(result);
            })));
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests {
    use std::cell::Cell;

    use gpui::TestAppContext;
    use ruviform_ui::image::{ImageFit, ImagePixelFormat, ImageSlotSpec};
    use ruviform_ui::view::{
        A11ySpec, AttachEpochAllocator, ComponentSpec, ComponentVisualState, ViewHost, ViewSpec,
    };
    use ruviform_ui::{ViewInstanceId, WindowSpec};

    use super::*;
    use crate::ViewMount;

    #[test]
    fn bursts_coalesce_and_invalid_owner_pin_never_binds() {
        let mut cx = TestAppContext::single();
        let mut driver = GpuiDriver::new();
        let view = ViewInstanceId::new(1).unwrap();
        let epoch = AttachEpochAllocator::new().mint();
        let mut host = ViewHost::new(view, epoch);
        host.mount(ViewSpec {
            root: ComponentSpec::ImageSlot(ImageSlotSpec {
                key: "picture".into(),
                size: None,
                fit: ImageFit::Contain,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .unwrap();
        let generation = host.generation();
        let window = driver
            .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
            .unwrap();
        driver.settle_for_test(&mut cx, |_, _| {});
        let pin = ViewMountPin::new(window, view, epoch, generation);
        let reply = Rc::new(Cell::new(None));
        let out = Rc::clone(&reply);
        driver.bind_image_slot(pin, "picture".into(), move |r| out.set(Some(r)));
        driver.settle_for_test(&mut cx, |_, _| {});
        let port = reply.take().unwrap().unwrap();
        for channel in 0..=255 {
            port.present(Some(
                CpuImage::new(
                    1,
                    1,
                    4,
                    ImagePixelFormat::StraightSrgbRgba8,
                    vec![channel, 42, 241, 255],
                )
                .unwrap(),
            ))
            .unwrap();
        }
        assert_eq!(driver.inner.borrow().ops.len(), 1);
        driver.settle_for_test(&mut cx, |_, _| {});
        let slot = port.slot.upgrade().unwrap();
        assert_eq!(
            slot.borrow().current.as_ref().unwrap().as_bytes(0),
            Some([241, 42, 255, 255].as_slice())
        );
        let out = Rc::clone(&reply);
        driver.bind_image_slot(
            ViewMountPin {
                generation: generation + 1,
                ..pin
            },
            "picture".into(),
            move |r| out.set(Some(r)),
        );
        driver.settle_for_test(&mut cx, |_, _| {});
        assert!(matches!(
            reply.take(),
            Some(Err(ImagePortError::Mount(ViewUpdateError::MountMismatch)))
        ));
    }
}
