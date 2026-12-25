use super::*;
use std::cell::RefCell;
use std::rc::Rc;

use ruviform_ui::image::{CpuImage, ImageFit, ImagePixelFormat, ImageSlotSpec};
use ruviform_ui::{LogicalSize, WindowSpec};
use ruviform_ui_gpui::{GpuiObserver, ImagePortError, ViewMountPin};

fn spec() -> ViewSpec {
    ViewSpec {
        root: ComponentSpec::ImageSlot(ImageSlotSpec {
            key: "picture".into(),
            size: Some([64_u16.try_into().unwrap(), 32_u16.try_into().unwrap()]),
            fit: ImageFit::Cover,
            a11y: A11ySpec::default(),
            visual: ComponentVisualState::default(),
        }),
    }
}

fn frame(pixels: [[u8; 4]; 4]) -> CpuImage {
    let mut bytes = Vec::new();
    for row in pixels.as_chunks::<2>().0 {
        bytes.extend_from_slice(&row[0]);
        bytes.extend_from_slice(&row[1]);
        bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]); // padding must not reach the next row
    }
    CpuImage::new(2, 2, 12, ImagePixelFormat::StraightSrgbRgba8, bytes).unwrap()
}

pub(super) fn exercise() {
    let mut gui = GpuiObserver::offscreen().unwrap();
    let mut epochs = AttachEpochAllocator::new();
    let id = ViewInstanceId::new(4).unwrap();
    let mut host = ViewHost::new(id, epochs.mint());
    host.mount(spec()).unwrap();
    let (epoch, generation) = (host.attach_epoch(), host.generation());
    let logical_size = LogicalSize::new(96, 64);
    let window = gui
        .driver_mut()
        .create_view_window(
            &WindowSpec {
                logical_size,
                ..WindowSpec::default()
            },
            ViewMount { host, theme: None },
        )
        .unwrap();
    gui.settle(|_, _| {});
    gui.set_offscreen_viewport(window, logical_size, 1.0)
        .unwrap();
    let pin = ViewMountPin::new(window, id, epoch, generation);
    let delivered = Rc::new(RefCell::new(None));
    let out = Rc::clone(&delivered);
    gui.driver()
        .bind_image_slot(pin, "picture".into(), move |result| {
            *out.borrow_mut() = Some(result);
        });
    gui.settle(|_, _| {});
    let port = delivered.take().unwrap().unwrap();
    let read = |gui: &mut GpuiObserver| gui.capture_offscreen(window).unwrap().frame.image;
    let blank = read(&mut gui);
    let a = [
        [240, 16, 32, 255],
        [16, 220, 48, 255],
        [24, 36, 248, 255],
        [228, 188, 12, 255],
    ];
    let b = [
        [0, 228, 192, 255],
        [216, 0, 144, 255],
        [216, 144, 0, 255],
        [108, 0, 252, 255],
    ];
    // Cover scales the 2x2 image to 64x64 and crops 16 logical px on both
    // vertical sides. Sample near the centers of its four source texels.
    let verify = |shot: &RgbaImage, colors: [[u8; 4]; 4]| {
        for ((x, y), expected) in [(16, 0), (48, 0), (16, 31), (48, 31)]
            .into_iter()
            .zip(colors)
        {
            let i = 4 * (y * 96 + x);
            for (got, want) in shot.pixels()[i..i + 4].iter().zip(expected) {
                assert!(
                    got.abs_diff(want) <= 12,
                    "pixel at ({x},{y}): {:?} != {expected:?}",
                    &shot.pixels()[i..i + 4]
                );
            }
        }
        // A cover implementation must not grow/paint outside the view's box.
        for y in 0..64 {
            for x in 0..96 {
                if x >= 64 || y >= 32 {
                    let i = 4 * (y * 96 + x);
                    assert_eq!(&shot.pixels()[i..i + 4], &blank.pixels()[i..i + 4]);
                }
            }
        }
    };
    port.present(Some(frame(a))).unwrap();
    gui.settle(|_, _| {});
    verify(&read(&mut gui), a);
    for _ in 0..8 {
        port.present(Some(frame(a))).unwrap();
    }
    port.present(Some(frame(b))).unwrap();
    gui.settle(|_, _| {});
    verify(&read(&mut gui), b);
    port.present(None).unwrap();
    gui.settle(|_, _| {});
    assert_eq!(read(&mut gui), blank);

    let replacement = mount("replacement");
    gui.driver()
        .queue_view_update(pin, replacement.host.spec().unwrap().clone(), |r| {
            r.unwrap();
        });
    gui.settle(|_, _| {});
    assert_eq!(port.present(Some(frame(a))), Err(ImagePortError::Retired));
    gui.driver().queue_view_update(pin, spec(), |r| r.unwrap());
    gui.settle(|_, _| {});
    assert_eq!(read(&mut gui), blank);
    assert_eq!(port.present(Some(frame(b))), Err(ImagePortError::Retired));
}
