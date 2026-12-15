//! Separate from `real_window` (X11/OS capture) and from toolkit-only tests.
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ButtonSpec, ComponentSpec, ComponentVisualState, ViewHost,
    ViewSpec,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use ruviform_ui_gpui::OffscreenFrame;
use ruviform_ui_gpui::{OffscreenError, ViewMount, render_offscreen};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use ruviform_ui_test::golden::{CapturePath, RgbaImage};

fn mount(label: &str) -> ViewMount {
    let mut ids = AttachEpochAllocator::new();
    let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), ids.mint());
    host.mount(ViewSpec {
        root: ComponentSpec::Button(ButtonSpec {
            key: "button".into(),
            label: label.into(),
            target: "fixture".into(),
            action: "press".into(),
            params: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    })
    .unwrap();
    ViewMount { host, theme: None }
}

#[test]
fn rejects_invalid_viewport_without_creating_a_device() {
    assert!(matches!(
        render_offscreen(mount("Play"), 0, 80),
        Err(OffscreenError::InvalidViewport)
    ));
    assert!(matches!(
        render_offscreen(mount("Play"), 128, 2049),
        Err(OffscreenError::InvalidViewport)
    ));
}

#[test]
fn rejects_unmounted_view_without_creating_a_device() {
    let mut epochs = AttachEpochAllocator::new();
    let host = ViewHost::new(ViewInstanceId::new(1).unwrap(), epochs.mint());
    assert!(matches!(
        render_offscreen(ViewMount { host, theme: None }, 320, 200),
        Err(OffscreenError::Unmounted)
    ));
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[test]
fn does_not_fallback_to_os_display() {
    assert!(matches!(
        render_offscreen(mount("Play"), 320, 200),
        Err(OffscreenError::Unsupported)
    ));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
#[ignore = "requires a real GPUI offscreen GPU device; Linux software Vulkan is sufficient"]
fn actual_offscreen_frame_is_nonblank_repeatable_and_changes_with_the_view() {
    if cfg!(target_os = "linux") {
        assert_eq!(std::env::var_os("DISPLAY"), None);
        assert_eq!(std::env::var_os("WAYLAND_DISPLAY"), None);
    }
    let _ = env_logger::try_init();
    assert_eq!(OffscreenFrame::CAPTURE_PATH, CapturePath::Offscreen);
    let a = render_offscreen(mount("Play"), 320, 200)
        .expect("use a platform with a GPU readback backend");
    let b = render_offscreen(mount("Play"), 320, 200).expect("same mounted view");
    let c = render_offscreen(mount("STOP"), 320, 200).expect("changed view");
    assert_eq!(
        (a.image.width(), a.image.height(), a.scale_factor),
        (320, 200, 1.0)
    );
    let base = a.image.pixels().as_chunks::<4>().0;
    let changed_frame = c.image.pixels().as_chunks::<4>().0;
    // Inside the expected upper-left button inset, clear of its 1 px
    // border and left-hand label padding. Independent known fallback RGB.
    let interior = a.image.pixel(6, 6).expect("in viewport");
    assert_eq!(interior, [0x1d, 0x23, 0x2a, 255]);
    assert!(base.iter().any(|p| p != &base[0]));
    assert_eq!(a.image, b.image);
    let changed = base
        .iter()
        .zip(changed_frame)
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed > 0);
    println!(
        "GPUI offscreen 320x200 scale 1; repeat matched; upper-left button RGB verified; label mutation: {changed} changing pixels"
    );
    let png = a.image.to_png().expect("encode measured pixels");
    assert_eq!(RgbaImage::from_png(&png).unwrap(), a.image);
}
