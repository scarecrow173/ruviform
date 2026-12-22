//! Separate from `real_window` (X11/OS capture) and from toolkit-only tests.
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ButtonSpec, ComponentSpec, ComponentVisualState, ViewHost,
    ViewSpec,
};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use ruviform_ui_gpui::OffscreenFrame;
use ruviform_ui_gpui::{OffscreenError, ViewMount, render_offscreen};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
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

#[cfg(target_os = "macos")]
#[test]
fn rejects_macos_worker_before_initializing_gpui() {
    std::thread::spawn(|| {
        assert!(matches!(
            render_offscreen(mount("Play"), 320, 200),
            Err(OffscreenError::Backend(reason)) if reason.contains("main thread")
        ));
    })
    .join()
    .unwrap();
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

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
#[test]
fn does_not_fallback_to_os_display() {
    assert!(matches!(
        render_offscreen(mount("Play"), 320, 200),
        Err(OffscreenError::Unsupported)
    ));
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
#[ignore = "requires a real GPUI offscreen GPU device"]
fn actual_offscreen_frame_is_nonblank_repeatable_and_changes_with_the_view() {
    check_single_frame();
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn print_offscreen_environment() {
    let backend = if cfg!(target_os = "windows") {
        "D3D11"
    } else if cfg!(target_os = "macos") {
        "Metal"
    } else {
        "wgpu/Vulkan"
    };
    let text_system = if cfg!(target_os = "windows") {
        "DirectWriteTextSystem"
    } else if cfg!(target_os = "macos") {
        "AppleTextSystem"
    } else {
        "CosmicTextSystem"
    };
    let renderer = gpui_platform::current_headless_renderer()
        .expect("headless renderer factory")
        .expect("supported headless renderer");
    let adapter = renderer.gpu_specs().map_or_else(
        || "unreported".to_string(),
        |specs| {
            format!(
                "{}; driver {} {}; software_emulated={}",
                specs.device_name, specs.driver_name, specs.driver_info, specs.is_software_emulated
            )
        },
    );
    println!(
        "GPUI offscreen environment: os={}; backend={backend}; text={text_system}; logical_font=.SystemUIFont; adapter={adapter}",
        std::env::consts::OS
    );
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn changed_pixels(a: &RgbaImage, b: &RgbaImage) -> usize {
    a.pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels().as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count()
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) fn check_single_frame() {
    if cfg!(target_os = "linux") {
        assert_eq!(std::env::var_os("DISPLAY"), None);
        assert_eq!(std::env::var_os("WAYLAND_DISPLAY"), None);
    }
    let _ = env_logger::try_init();
    print_offscreen_environment();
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
    // Inside the expected upper-left button inset, clear of its 1 px
    // border and left-hand label padding. Independent known fallback RGB.
    let interior = a.image.pixel(6, 6).expect("in viewport");
    assert_eq!(interior, [0x1d, 0x23, 0x2a, 255]);
    assert!(base.iter().any(|p| p != &base[0]));
    assert_eq!(a.image, b.image);
    let changed = changed_pixels(&a.image, &c.image);
    assert!(changed > 0);
    println!(
        "GPUI offscreen 320x200 scale 1; repeat matched; upper-left button RGB verified; label mutation: {changed} changing pixels"
    );
    let png = a.image.to_png().expect("encode measured pixels");
    assert_eq!(RgbaImage::from_png(&png).unwrap(), a.image);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) mod live {
    use super::{
        A11ySpec, AttachEpochAllocator, ButtonSpec, ComponentSpec, ComponentVisualState,
        OffscreenError, RgbaImage, ViewHost, ViewInstanceId, ViewMount, ViewSpec, changed_pixels,
        mount,
    };
    use ruviform_ui::view::{TabSpec, TabsSelectionSpec, TabsSpec};
    use ruviform_ui::{LogicalSize, WindowDriver, WindowId, WindowSpec};
    use ruviform_ui_gpui::{GpuiGuiTest, SessionFrame};
    use ruviform_ui_test::scenario::visual::{CaptureOutcome, VisualGuiTest};
    use ruviform_ui_test::{
        ScenarioCapability, ScenarioError, ScenarioTarget, SemanticGuiTest, TargetQuery,
    };
    use ruviform_ui_theme::{ThemeResolver, TokenDocument};

    fn tabs() -> ViewMount {
        let mut epochs = AttachEpochAllocator::new();
        let mut host = ViewHost::new(ViewInstanceId::new(2).unwrap(), epochs.mint());
        let tab = |name: &str| TabSpec {
            key: format!("tab.{name}").as_str().into(),
            title: name.into(),
            child: Box::new(ComponentSpec::Button(ButtonSpec {
                key: name.into(),
                label: name.into(),
                target: "fixture".into(),
                action: "press".into(),
                params: None,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })),
        };
        host.mount(ViewSpec {
            root: ComponentSpec::Tabs(TabsSpec {
                key: "tabs".into(),
                active: 0,
                tabs: vec![tab("Mix"), tab("Edit")],
                selection: Some(TabsSelectionSpec {
                    target: "fixture".into(),
                }),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .unwrap();
        ViewMount { host, theme: None }
    }

    fn open(gui: &mut GpuiGuiTest, mount: ViewMount) -> WindowId {
        let logical_size = LogicalSize::new(320, 200);
        let id = gui
            .observer_mut()
            .driver_mut()
            .create_view_window(
                &WindowSpec {
                    logical_size,
                    ..WindowSpec::default()
                },
                mount,
            )
            .unwrap();
        gui.settle().unwrap();
        gui.observer_mut()
            .set_offscreen_viewport(id, logical_size, 1.0)
            .unwrap();
        id
    }

    fn selected(shot: &SessionFrame) -> Option<usize> {
        shot.observation
            .components
            .iter()
            .find(|c| c.key == "tabs".into())
            .unwrap()
            .snapshot
            .selected
    }

    #[test]
    #[ignore = "requires a production GPUI renderer"]
    fn repeated_readback_tracks_live_toolkit_input_and_never_reuses_lost_pixels() {
        check_live_input();
    }

    pub(crate) fn check_live_input() {
        let mut gui = GpuiGuiTest::offscreen().unwrap();
        assert!(
            gui.capabilities()
                .contains(&ScenarioCapability::VisualCapture)
        );
        let a = open(&mut gui, tabs());
        let b = open(&mut gui, mount("Play"));
        let query = TargetQuery::new(a, ViewInstanceId::new(2).unwrap());
        let window = gui.resolve_target(&query).unwrap();
        let component = gui.resolve_target(&query.component("Mix".into())).unwrap();
        let ticket = gui.observer_mut().inspect_frame(&window).unwrap();
        let before = gui.observer_mut().capture_offscreen(a).unwrap();
        assert!(ticket.serial() < before.serial);
        assert!(
            gui.observer_mut()
                .simulate(
                    &ticket,
                    ruviform_ui_gpui::SimulatedInput::Key("right".into())
                )
                .is_err()
        );
        let other = gui.observer_mut().capture_offscreen(b).unwrap();
        assert_eq!(selected(&before), Some(0));
        assert!(matches!(
            before.component_image(&"Edit".into()),
            Err(OffscreenError::NoRegion)
        ));
        let crop = before.component_image(&"Mix".into()).unwrap();
        let CaptureOutcome::Captured(same) = gui.capture_frame(&component).unwrap() else {
            panic!("no live region");
        };
        assert_eq!(same, crop);
        assert!(same.height() < before.frame.image.height());
        assert_eq!(RgbaImage::from_png(&same.to_png().unwrap()).unwrap(), same);
        let CaptureOutcome::Captured(full) = gui.capture_frame(&window).unwrap() else {
            panic!("no live window");
        };
        assert_eq!(full, before.frame.image);

        gui.observer_mut()
            .press_tab_key(a, &"tabs".into(), "right")
            .unwrap();
        gui.settle().unwrap();
        let after = gui.observer_mut().capture_offscreen(a).unwrap();
        assert!(after.serial > before.serial);
        assert_eq!(after.observation.window, a);
        assert_eq!(
            after.observation.attach_epoch,
            before.observation.attach_epoch
        );
        assert_eq!(after.observation.generation, before.observation.generation);
        assert_eq!(selected(&after), Some(1));
        assert!(gui.capture_frame(&component).is_err());
        let changed = changed_pixels(&before.frame.image, &after.frame.image);
        assert!(changed > 0);
        println!(
            "GPUI simulated right key, live selection 0 -> 1: {changed} changed pixels; independent second window stable"
        );
        assert_eq!(
            other.frame.image,
            gui.observer_mut().capture_offscreen(b).unwrap().frame.image
        );
        gui.detach_view(a, "stale control").unwrap();
        assert!(gui.capture_frame(&window).is_err());
        let retired = gui
            .resolve_target(&TargetQuery::new(b, other.observation.view))
            .unwrap();
        gui.observer_mut().driver_mut().destroy_window(b).unwrap();
        assert!(matches!(
            gui.observer_mut().capture_offscreen(b),
            Err(OffscreenError::Pending)
        ));
        gui.settle().unwrap();
        assert!(matches!(
            gui.observer_mut().capture_offscreen(b),
            Err(OffscreenError::Unmounted)
        ));
        check_recreated_frame(&mut gui, &retired, &other.frame.image);
    }

    fn check_recreated_frame(
        gui: &mut GpuiGuiTest,
        retired: &ScenarioTarget,
        original: &RgbaImage,
    ) {
        // Same live application, same logical View identity and component
        // key. Only a newly allocated window owns this changed label.
        let fresh = open(gui, mount("Recreated"));
        assert_ne!(fresh, retired.window);
        let target = gui
            .resolve_target(&TargetQuery::new(fresh, retired.view))
            .unwrap();
        let shot = gui.observer_mut().capture_offscreen(fresh).unwrap();
        assert_eq!(shot.observation.window, fresh);
        assert_eq!(shot.observation.view, retired.view);
        assert_eq!(shot.frame.image.pixel(6, 6), Some([0x1d, 0x23, 0x2a, 255]));
        let recreated_changed = changed_pixels(&shot.frame.image, original);
        assert!(recreated_changed > 0);
        println!(
            "GPUI recreated window retained the logical view identity: {recreated_changed} changed pixels"
        );
        let CaptureOutcome::Captured(repeated) = gui.capture_frame(&target).unwrap() else {
            panic!("recreated window must return current scene pixels");
        };
        assert_eq!(repeated, shot.frame.image);
        assert!(matches!(
            gui.capture_frame(retired),
            Err(ScenarioError::NoSuchWindow { window }) if window == retired.window
        ));
        assert!(matches!(
            gui.observer_mut().capture_offscreen(retired.window),
            Err(OffscreenError::Unmounted)
        ));
    }

    #[test]
    #[ignore = "requires a production GPUI renderer"]
    fn actual_scene_resizes_scales_and_rethemes_without_remounting() {
        check_viewport_and_theme();
    }

    pub(crate) fn check_viewport_and_theme() {
        let mut gui = GpuiGuiTest::offscreen().unwrap();
        let id = open(&mut gui, mount("Play"));
        let obs = gui.observer_mut();
        let base = obs.capture_offscreen(id).unwrap();
        assert_eq!(base.theme_mode, None);
        let size = LogicalSize::new(321, 211);
        for scale in [0.0, 0.5, 2.5, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                obs.set_offscreen_viewport(id, size, scale),
                Err(OffscreenError::InvalidViewport)
            ));
        }
        for bad in [LogicalSize::new(0, 200), LogicalSize::new(32, 2049)] {
            assert!(matches!(
                obs.set_offscreen_viewport(id, bad, 1.0),
                Err(OffscreenError::InvalidViewport)
            ));
            assert!(
                obs.driver_mut()
                    .create_view_window(
                        &WindowSpec {
                            logical_size: bad,
                            ..WindowSpec::default()
                        },
                        mount("bad")
                    )
                    .is_err()
            );
        }
        assert_eq!(
            base.frame.image,
            obs.capture_offscreen(id).unwrap().frame.image
        );
        let doc = TokenDocument::from_json(include_str!(
            "../../ruviform-ui-test/fixtures/themes/audiolens-dark.dtcg.json"
        ))
        .unwrap();
        obs.set_offscreen_theme(id, &ThemeResolver::resolve(&[doc], "dark").unwrap())
            .unwrap();
        let themed = obs.capture_offscreen(id).unwrap();
        assert_eq!(themed.observation.view, base.observation.view);
        assert_eq!(
            themed.observation.attach_epoch,
            base.observation.attach_epoch
        );
        assert_eq!(themed.observation.generation, base.observation.generation);
        assert_eq!(themed.theme_mode.as_deref(), Some("dark"));
        assert_eq!(
            themed.frame.image.pixel(6, 6),
            Some([0x17, 0x1d, 0x25, 255])
        );
        let theme_changed = changed_pixels(&themed.frame.image, &base.frame.image);
        assert!(theme_changed > 0);
        println!("GPUI fixed dark theme without remount: {theme_changed} changed pixels");
        // Sample (6, 6) logical px inside the 8 px left padding at each scale.
        for (scale, w, h, inset) in [(1.5, 482, 317, 9), (2.0, 642, 422, 12), (1.0, 321, 211, 6)] {
            obs.set_offscreen_viewport(id, size, scale).unwrap();
            let shot = obs.capture_offscreen(id).unwrap();
            assert_eq!(shot.viewport, size);
            assert_eq!(shot.observation.attach_epoch, base.observation.attach_epoch);
            assert_eq!(shot.observation.generation, base.observation.generation);
            assert_eq!(
                (
                    shot.frame.image.width(),
                    shot.frame.image.height(),
                    shot.frame.scale_factor
                ),
                (w, h, f64::from(scale))
            );
            let crop = shot.component_image(&"button".into()).unwrap();
            assert_eq!(crop.pixel(inset, inset), Some([0x17, 0x1d, 0x25, 255]));
            println!(
                "GPUI simulated {size:?} at {scale}: {w}x{h}, button {}x{}",
                crop.width(),
                crop.height()
            );
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
#[ignore = "requires a production GPUI renderer"]
fn fixed_theme_batch_updates_real_pixels_only_after_all_mounts_validate() {
    use ruviform_ui::{LogicalSize, WindowSpec};
    use ruviform_ui_gpui::{FixedThemeTarget, GpuiGuiTest};
    use ruviform_ui_test::SemanticGuiTest;
    use ruviform_ui_theme::{ThemeResolver, TokenDocument};
    use std::{cell::Cell, rc::Rc};

    let mut gui = GpuiGuiTest::offscreen().unwrap();
    let size = LogicalSize::new(320, 200);
    let mut pins = Vec::new();
    let mut before = Vec::new();
    let mut epochs = AttachEpochAllocator::new();
    for n in 1..=2 {
        let mut host = ViewHost::new(ViewInstanceId::new(n).unwrap(), epochs.mint());
        host.mount(mount("Play").host.spec().unwrap().clone())
            .unwrap();
        let fields = (host.view_id(), host.attach_epoch(), host.generation());
        let window = gui
            .observer_mut()
            .driver_mut()
            .create_view_window(
                &WindowSpec {
                    logical_size: size,
                    ..WindowSpec::default()
                },
                ViewMount { host, theme: None },
            )
            .unwrap();
        gui.settle().unwrap();
        gui.observer_mut()
            .set_offscreen_viewport(window, size, 1.0)
            .unwrap();
        before.push(
            gui.observer_mut()
                .capture_offscreen(window)
                .unwrap()
                .frame
                .image,
        );
        pins.push(FixedThemeTarget::new(window, fields.0, fields.1, fields.2));
    }
    let doc = TokenDocument::from_json(include_str!(
        "../../ruviform-ui-test/fixtures/themes/audiolens-dark.dtcg.json"
    ))
    .unwrap();
    let theme = ThemeResolver::resolve(&[doc], "dark").unwrap();
    for valid in [false, true] {
        let result = Rc::new(Cell::new(None));
        let reply = result.clone();
        let mut targets = pins.clone();
        if !valid {
            targets[1].generation += 1;
        }
        gui.observer()
            .driver()
            .queue_fixed_theme(targets, theme.clone(), move |r| reply.set(Some(r.is_ok())));
        assert_eq!(result.get(), None);
        assert!(matches!(
            gui.observer_mut().capture_offscreen(pins[0].window),
            Err(OffscreenError::Pending)
        ));
        gui.settle().unwrap();
        assert_eq!(result.get(), Some(valid));
        for (pin, old) in pins.iter().zip(&before) {
            let shot = gui.observer_mut().capture_offscreen(pin.window).unwrap();
            assert_eq!(shot.observation.attach_epoch, pin.attach_epoch);
            assert_eq!(shot.observation.generation, pin.generation);
            if valid {
                assert_eq!(shot.theme_mode.as_deref(), Some("dark"));
                assert_eq!(shot.frame.image.pixel(6, 6), Some([0x17, 0x1d, 0x25, 255]));
                let changed = changed_pixels(&shot.frame.image, old);
                assert!(changed > 0);
                println!(
                    "GPUI validated fixed-theme batch window {}: {changed} changed pixels",
                    pin.window
                );
            } else {
                assert_eq!(shot.theme_mode, None);
                assert_eq!(&shot.frame.image, old);
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[path = "offscreen/mounted_image.rs"]
mod mounted_image;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
#[ignore = "requires a production GPUI renderer"]
fn mounted_cpu_image_replaces_clears_clips_and_rejects_retired_producer() {
    mounted_image::exercise();
}
