//! Direct driver calls after the first paint of a static native slot.
use ruviform_ui::view::{
    A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, NativeSlotSpec,
    PanelSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{
    LogicalRect, SlotCapabilities, SlotGeometry, SlotSpec, SlotVisibility, Support, ViewInstanceId,
    WindowId,
};

use super::ViewMount;

pub(super) fn key() -> ComponentKey {
    ComponentKey::from("editor")
}

pub(super) fn mount() -> ViewMount {
    let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
    host.mount(ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: ComponentKey::from("root"),
            title: None,
            children: vec![ComponentSpec::NativeSlot(NativeSlotSpec {
                key: key(),
                min_size: Some([64.0, 64.0]),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    })
    .unwrap();
    ViewMount { host, theme: None }
}

pub(super) fn spec(window: WindowId) -> SlotSpec {
    SlotSpec {
        window,
        view: ViewInstanceId::new(1).unwrap(),
        geometry: SlotGeometry {
            rect: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0,
            },
            scale_factor: 1.0,
        },
        visibility: SlotVisibility::Hidden,
        capabilities: SlotCapabilities {
            attach_parent: Support::Supported,
            hide_show: Support::Supported,
            clip: Support::Supported,
            ..SlotCapabilities::default()
        },
    }
}

#[cfg(feature = "gpui-test")]
mod simulated {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::TestAppContext;
    use ruviform_ui::{SurfaceSlotId, UiError, WindowDriver, WindowSpec};

    use super::*;
    use crate::GpuiDriver;

    fn mounted() -> (TestAppContext, GpuiDriver, WindowId, SurfaceSlotId) {
        let mut driver = GpuiDriver::new();
        let window = driver
            .create_view_window(&WindowSpec::default(), mount())
            .unwrap();
        let mut cx = TestAppContext::single();
        driver.settle_for_test(&mut cx, |_, _| {});
        let slot = driver.surface().declare_slot(spec(window)).unwrap();
        (cx, driver, window, slot)
    }

    #[test]
    fn direct_idle_slot_simulated() {
        let (mut cx, mut driver, window, slot) = mounted();
        let surface = driver.surface();
        let current = || surface.spec(slot).unwrap().unwrap();
        assert_eq!(current(), spec(window));
        driver.bind_native_slot(window, key(), slot).unwrap();
        driver.settle_for_test(&mut cx, |_, _| {});
        assert!(cx.run_frame());
        let projected = current();
        assert_eq!(projected.visibility, SlotVisibility::Visible);
        assert!(projected.geometry.rect.width > 2.0 && projected.geometry.rect.height > 2.0);

        driver.unbind_native_slot(window, &key()).unwrap();
        driver.settle_for_test(&mut cx, |_, _| {});
        assert!(cx.run_frame());
        assert_eq!(current().visibility, SlotVisibility::Hidden);
    }

    #[test]
    fn rejected_changes_do_not_notify_the_view() {
        let (mut cx, mut driver, window, slot) = mounted();
        let view = driver.view_for_test(&mut cx, window).unwrap();
        let notified = Rc::new(Cell::new(false));
        let seen = notified.clone();
        let _subscription = cx.update(|app| app.observe(&view, move |_, _| seen.set(true)));
        driver.bind_native_slot(window, key(), slot).unwrap();
        driver.settle_for_test(&mut cx, |_, _| {});
        assert!(notified.replace(false));
        assert!(cx.run_frame());

        assert!(matches!(
            driver.bind_native_slot(window, key(), slot),
            Err(UiError::Host { .. })
        ));
        assert!(matches!(
            driver.unbind_native_slot(window, &ComponentKey::from("absent")),
            Err(UiError::Host { .. })
        ));
        driver.settle_for_test(&mut cx, |_, _| {});
        assert!(!notified.get());
        assert_eq!(
            driver.surface().spec(slot).unwrap().unwrap().visibility,
            SlotVisibility::Visible
        );
    }

    #[test]
    fn window_destroyed_before_slot_invalidation_drains() {
        let (mut cx, mut driver, window, slot) = mounted();
        let handle = driver.window_of(window).unwrap();
        driver.bind_native_slot(window, key(), slot).unwrap();
        cx.update(|app| {
            handle
                .update(app, |_, window, _| window.remove_window())
                .unwrap();
        });
        driver.settle_for_test(&mut cx, |_, _| {});
        assert!(!driver.windows().contains(&window));
        assert!(driver.view_for_test(&mut cx, window).is_none());
    }
}
