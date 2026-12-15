//! A focusable separator occupies exactly the clipped hitbox. Build it
//! at prepaint, when bounds are known; unavailable splitters never enter
//! tab navigation or advertise an adjustable value.
use super::{Bounds, Handle, Input, Pixels, Rc, RvfView, Window, axis};
use gpui::{
    AccessibleAction, AnyElement, App, Context, Hitbox, HitboxId, InteractiveElement, IntoElement,
    KeyDownEvent, Orientation, Role, StatefulInteractiveElement, Styled, div,
};
use ruviform_ui::{Axis, view::SplitterRange};

const STEP: f64 = 8.;

impl Handle {
    pub(super) fn adjust(
        &self,
        view: &mut RvfView,
        bounds: Bounds<Pixels>,
        pointer: f64,
        window: &Window,
        cx: &mut Context<RvfView>,
    ) {
        if window.captured_hitbox().is_some() || view.splitter.0.borrow().is_some() {
            return;
        }
        let (origin, length) = axis(bounds, self.horizontal);
        // Exactly the ordinary press/release path: no second command,
        // reducer, receipt, or mutable copy of the model.
        if let Ok(ticket) =
            view.host
                .begin_splitter(self.generation, &self.key, &self.config, origin, length)
            && ticket.release(&mut view.host, pointer).is_ok()
        {
            view.flush_events(cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn keyboard(
        &self,
        bounds: Bounds<Pixels>,
        hit: &Hitbox,
        dispatch: Rc<impl Fn(HitboxId, Input, &mut Window, &mut App) + 'static>,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<(AnyElement, SplitterRange)> {
        let (origin, length) = axis(bounds, self.horizontal);
        let (axis, orientation, label, down, up) = if self.horizontal {
            (
                Axis::Horizontal,
                Orientation::Vertical,
                "Pane width",
                "left",
                "right",
            )
        } else {
            (
                Axis::Vertical,
                Orientation::Horizontal,
                "Pane height",
                "up",
                "down",
            )
        };
        let range = self.config.range(axis, self.ratio, length)?;
        let focus = self.focus.clone();
        let id = hit.id;
        let adjust = Rc::new(move |value, w: &mut Window, cx: &mut App| {
            dispatch(id, Input::Adjust(bounds, origin + value), w, cx);
        });
        let increase = adjust.clone();
        let decrease = adjust.clone();
        let mut element = div()
            .id(gpui::SharedString::from(format!(
                "dock-divider:{}",
                self.key
            )))
            .size_full()
            .track_focus(&self.focus)
            .role(Role::Splitter)
            .accessibility_id(self.key.0.clone())
            .aria_label(label)
            .aria_orientation(orientation)
            .aria_numeric_value(range.current)
            .aria_min_numeric_value(range.minimum)
            .aria_max_numeric_value(range.maximum)
            .aria_numeric_value_step(STEP)
            .on_a11y_action(AccessibleAction::Increment, move |_, w, cx| {
                increase(range.current + STEP, w, cx);
            })
            .on_a11y_action(AccessibleAction::Decrement, move |_, w, cx| {
                decrease(range.current - STEP, w, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, w, cx| {
                if !focus.is_focused(w) || event.keystroke.modifiers.modified() {
                    return;
                }
                let value = match event.keystroke.key.as_str() {
                    key if key == down => range.current - STEP,
                    key if key == up => range.current + STEP,
                    "home" => 0.,
                    "end" => length,
                    _ => return,
                };
                adjust(value, w, cx);
            })
            .into_any_element();
        element.prepaint_as_root(hit.bounds.origin, hit.bounds.size.into(), w, cx);
        Some((element, range))
    }
}
