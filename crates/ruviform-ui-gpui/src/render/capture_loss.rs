//! End pointer gestures when the platform revokes capture without losing
//! keyboard focus. A capture loss is not a synthetic mouse release.
use gpui::{Context, DispatchPhase, IntoElement, MouseCaptureLostEvent, Styled, canvas};
use ruviform_ui::behavior::{CancelReason, ControlInput};

use super::RvfView;

impl RvfView {
    pub(super) fn capture_loss_observer(cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        // A canvas contributes no hitbox or input interception. Register
        // once per paint, even when the original control is not hovered.
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |_: &MouseCaptureLostEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = entity.update(cx, |view, cx| {
                            view.cancel_captured_drags(cx);
                            view.cancel_splitter(window, cx);
                            view.cancel_tab_drag(window, cx);
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn cancel_captured_drags(&mut self, cx: &mut Context<Self>) {
        // Retire this pointer owner's ids before dispatch, so a second
        // capture-loss notification or late mouse-up cannot end them again.
        for (key, drag) in std::mem::take(&mut self.drags) {
            self.input(
                &key,
                ControlInput::Cancel {
                    gesture_id: drag.gesture_id,
                    reason: Some(CancelReason::from(CancelReason::LOST_POINTER_CAPTURE)),
                    seq: None,
                },
                cx,
            );
        }
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, MouseButton, TestAppContext, point, px};
    use ruviform_ui::behavior::{CommandIntent, DetachPolicy, ValueDescriptor};
    use ruviform_ui::dock::ViewInstanceId;
    use ruviform_ui::view::{
        A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, ControlSpec,
        Orientation, PanelSpec, ViewHost, ViewSpec,
    };

    use super::super::{RvfView, ViewPalette};
    use super::{CancelReason, MouseCaptureLostEvent};

    fn host() -> ViewHost {
        let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey::from("panel"),
                title: None,
                children: vec![ComponentSpec::Fader(ControlSpec {
                    key: ComponentKey::from("fader"),
                    control_id: None,
                    target: Some("mixer.fader".to_owned()),
                    descriptor: ValueDescriptor {
                        default_value: Some(0.5),
                        step: Some(0.05),
                        ..ValueDescriptor::ranged(0.0, 1.0)
                    },
                    orientation: Orientation::Vertical,
                    detach_policy: DetachPolicy::Cancel,
                    unsupported: false,
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                })],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .unwrap();
        host.drain_events();
        host
    }

    #[gpui::test]
    fn capture_loss_without_focus_loss_cancels_only_old_drag(cx: &mut TestAppContext) {
        let received = Rc::new(RefCell::new(Vec::<CommandIntent>::new()));
        let output = received.clone();
        let (view, ref mut cx) = cx.add_window_view(move |_, _| {
            RvfView::new(host(), ViewPalette::fallback(), move |intent| {
                output
                    .borrow_mut()
                    .push(serde_json::from_value(intent.params["intent"].clone()).unwrap());
            })
        });
        view.update_in(cx, |_view, window, _cx| window.activate_window());
        cx.run_until_parked();
        let key = ComponentKey::from("fader");
        let start = point(px(16.0), px(300.0));
        let end = point(px(16.0), px(200.0));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let old = view.update(cx, |view, _| view.drags[&key].gesture_id.clone());
        cx.update(|window, _| assert!(window.is_window_active()));

        cx.simulate_event(MouseCaptureLostEvent);
        cx.run_until_parked();
        cx.simulate_event(MouseCaptureLostEvent);
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, _| assert!(window.is_window_active()));
        view.update(cx, |view, _| {
            assert!(view.drags.is_empty());
            assert_eq!(
                view.host
                    .observe(&key)
                    .unwrap()
                    .committed
                    .unwrap()
                    .normalized,
                0.5,
            );
        });
        {
            let intents = received.borrow();
            assert_eq!(
                intents
                    .iter()
                    .filter(|intent| matches!(
                        intent,
                        CommandIntent::Cancel { gesture_id, reason, .. }
                            if gesture_id == &old && reason.0 == CancelReason::LOST_POINTER_CAPTURE
                    ))
                    .count(),
                1,
            );
            assert!(!intents.iter().any(|intent| matches!(
                intent, CommandIntent::Commit { gesture_id, .. } if gesture_id == &old
            )));
        }

        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let fresh = view.update(cx, |view, _| view.drags[&key].gesture_id.clone());
        assert_ne!(fresh, old);
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(received.borrow().iter().any(|intent| matches!(
            intent, CommandIntent::Commit { gesture_id, .. } if gesture_id == &fresh
        )));
    }
}
