//! A narrow, overlay hitbox, never a third flex item. Capture belongs
//! to the pressed handle and is handed to its freshly painted hitbox
//! only while it still owns the old one.
mod keyboard;
use super::{
    Bounds, ComponentKey, Context, FocusHandle, InteractiveElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Rc, RefCell,
    RvfView, SplitSpec, Styled, Subscription, Window, canvas, fill, px,
};
use gpui::{CursorStyle, DispatchPhase, Div, Hitbox, HitboxBehavior, HitboxId};
use ruviform_ui::view::{DockSplitterSpec, SplitterDrag};

struct Active {
    key: ComponentKey,
    ticket: SplitterDrag,
    capture: HitboxId,
    bounds: Bounds<Pixels>,
    focus: FocusHandle,
    _blur: Subscription,
    preview: Option<f64>,
    present: bool,
}

#[derive(Default)]
pub(super) struct State(
    Rc<RefCell<Option<Active>>>,
    #[cfg(feature = "gpui-test")] Measurements,
);

#[cfg(feature = "gpui-test")]
type Measurements = Rc<
    RefCell<
        Vec<(
            ComponentKey,
            ruviform_ui::LogicalRect,
            ruviform_ui::view::SplitterRange,
        )>,
    >,
>;

fn clear(active: &mut Option<Active>, window: &mut Window) {
    if let Some(drag) = active.take()
        && window.captured_hitbox() == Some(drag.capture)
    {
        window.release_pointer();
    }
}

fn coordinate(p: Point<Pixels>, horizontal: bool) -> f64 {
    f64::from(f32::from(if horizontal { p.x } else { p.y }))
}

fn axis(bounds: Bounds<Pixels>, horizontal: bool) -> (f64, f64) {
    let length = if horizontal {
        bounds.size.width
    } else {
        bounds.size.height
    };
    (
        coordinate(bounds.origin, horizontal),
        f64::from(f32::from(length)),
    )
}

fn bar(mut b: Bounds<Pixels>, horizontal: bool, ratio: f64, width: f32) -> Bounds<Pixels> {
    #[expect(clippy::cast_possible_truncation)]
    let ratio = ratio as f32;
    if horizontal {
        b.origin.x += b.size.width * ratio - px(width / 2.);
        b.size.width = px(width);
    } else {
        b.origin.y += b.size.height * ratio - px(width / 2.);
        b.size.height = px(width);
    }
    b
}

#[derive(Clone, Copy)]
enum Input {
    Press(Bounds<Pixels>),
    Adjust(Bounds<Pixels>, f64),
    Preview(f64),
    Release(f64),
    Cancel,
}

struct Handle {
    key: ComponentKey,
    generation: u64,
    config: DockSplitterSpec,
    horizontal: bool,
    ratio: f64,
    focus: FocusHandle,
}

impl Handle {
    fn prepaint(
        &self,
        bounds: Bounds<Pixels>,
        active: &mut Option<Active>,
        w: &mut Window,
    ) -> (Option<Hitbox>, Option<f64>) {
        let (origin, length) = axis(bounds, self.horizontal);
        let hit = bar(bounds, self.horizontal, self.ratio, 6.).intersect(&w.content_mask().bounds);
        let available = self.config.ratio(origin, length, origin).is_some()
            && hit.size.width > px(0.)
            && hit.size.height > px(0.);
        let handle = available.then(|| w.insert_hitbox(hit, HitboxBehavior::BlockMouse));
        let mut preview = None;
        if let Some(d) = active.as_mut().filter(|d| d.key == self.key) {
            if let Some(h) = &handle
                && d.bounds == bounds
                && w.captured_hitbox() == Some(d.capture)
            {
                d.capture = h.id;
                w.capture_pointer(h.id);
                preview = d.preview;
            } else {
                clear(active, w);
            }
        }
        (handle, preview)
    }

    fn press(
        &self,
        view: &mut RvfView,
        hit: HitboxId,
        bounds: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<RvfView>,
    ) {
        let (origin, length) = axis(bounds, self.horizontal);
        if w.captured_hitbox().is_some() {
            return;
        }
        let Ok(ticket) =
            view.host
                .begin_splitter(self.generation, &self.key, &self.config, origin, length)
        else {
            return;
        };
        w.focus(&self.focus, cx);
        w.capture_pointer(hit);
        let blur = cx.on_blur(&self.focus, w, RvfView::cancel_splitter);
        *view.splitter.0.borrow_mut() = Some(Active {
            key: self.key.clone(),
            ticket,
            capture: hit,
            bounds,
            focus: self.focus.clone(),
            _blur: blur,
            preview: None,
            present: false,
        });
        cx.stop_propagation();
        cx.notify();
    }
}

fn listen(
    w: &mut Window,
    hit: Hitbox,
    bounds: Bounds<Pixels>,
    horizontal: bool,
    dispatch: Rc<impl Fn(HitboxId, Input, &mut Window, &mut gpui::App) + 'static>,
) {
    let id = hit.id;
    let begin = Rc::clone(&dispatch);
    let drag = Rc::clone(&dispatch);
    w.on_mouse_event(move |ev: &MouseDownEvent, phase, w, cx| {
        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && hit.is_hovered(w) {
            begin(id, Input::Press(bounds), w, cx);
        }
    });
    w.on_mouse_event(move |ev: &MouseMoveEvent, phase, w, cx| {
        if phase == DispatchPhase::Capture {
            let input = if ev.dragging() {
                Input::Preview(coordinate(ev.position, horizontal))
            } else {
                Input::Cancel
            };
            drag(id, input, w, cx);
        }
    });
    w.on_mouse_event(move |ev: &MouseUpEvent, phase, w, cx| {
        if phase == DispatchPhase::Capture {
            let input = if ev.button == MouseButton::Left {
                Input::Release(coordinate(ev.position, horizontal))
            } else {
                Input::Cancel
            };
            dispatch(id, input, w, cx);
        }
    });
}

impl RvfView {
    #[cfg(feature = "gpui-test")]
    pub(crate) fn painted_splitters(&self) -> Vec<(ComponentKey, ruviform_ui::LogicalRect)> {
        self.splitter
            .1
            .borrow()
            .iter()
            .map(|(key, rect, _)| (key.clone(), *rect))
            .collect()
    }

    #[cfg(feature = "gpui-test")]
    pub(crate) fn splitter_ranges(
        &self,
    ) -> std::collections::BTreeMap<ComponentKey, ruviform_ui::view::SplitterRange> {
        self.splitter
            .1
            .borrow()
            .iter()
            .map(|(key, _, range)| (key.clone(), *range))
            .collect()
    }

    #[cfg(feature = "gpui-test")]
    pub(super) fn clear_splitter_bounds(&self) {
        self.splitter.1.borrow_mut().clear();
    }

    pub(super) fn cancel_splitter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.splitter.0.borrow().is_some() {
            clear(&mut self.splitter.0.borrow_mut(), window);
            cx.notify();
        }
    }

    pub(super) fn finish_splitter_frame(&self, window: &mut Window) {
        let mut active = self.splitter.0.borrow_mut();
        if let Some(drag) = active.as_mut() {
            if !drag.present || !drag.ticket.is_current(&self.host) {
                clear(&mut active, window);
            } else {
                drag.present = false;
            }
        }
    }

    fn splitter_pointer(
        &mut self,
        hit: HitboxId,
        input: Input,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut active = self.splitter.0.borrow_mut();
        let Some(drag) = active.as_mut().filter(|d| d.capture == hit) else {
            return;
        };
        cx.stop_propagation();
        if window.captured_hitbox() != Some(hit)
            || !drag.focus.is_focused(window)
            || !drag.ticket.is_current(&self.host)
        {
            clear(&mut active, window);
        } else if let Input::Release(pointer) = input {
            window.release_pointer();
            if let Some(drag) = active.take() {
                let _ = drag.ticket.release(&mut self.host, pointer);
            }
            drop(active);
            self.flush_events(cx);
            return;
        } else if let Input::Preview(pointer) = input
            && let Some(ratio) = drag.ticket.preview(pointer)
        {
            drag.preview = Some(ratio);
        } else {
            clear(&mut active, window);
        }
        cx.notify();
    }

    pub(super) fn add_splitter(
        &mut self,
        el: Div,
        split: &SplitSpec,
        binding: &DockSplitterSpec,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = split.key.clone();
        let horizontal = split.axis == ruviform_ui::Axis::Horizontal;
        let ratio = split.ratio;
        let state = Rc::clone(&self.splitter.0);
        let focus = state
            .borrow_mut()
            .as_mut()
            .filter(|d| d.key == key)
            .map_or_else(
                || self.control_focus(&key, cx),
                |d| {
                    d.present = true;
                    d.focus.clone()
                },
            );
        let handle = Rc::new(Handle {
            key,
            generation: self.host.generation(),
            config: binding.clone(),
            horizontal,
            ratio,
            focus: focus.clone(),
        });
        let source = Rc::clone(&handle);
        let listener = cx.listener(
            move |view, &(hit, input): &(HitboxId, Input), w, cx| match input {
                Input::Press(bounds) => source.press(view, hit, bounds, w, cx),
                Input::Adjust(bounds, pointer) => source.adjust(view, bounds, pointer, w, cx),
                _ => view.splitter_pointer(hit, input, w, cx),
            },
        );
        // Atomic adjustments are independent of pointer state. Only
        // the captured splitter can continue or finish a drag.
        let current = Rc::clone(&state);
        let dispatch = Rc::new(move |id, input, w: &mut Window, cx: &mut gpui::App| {
            if matches!(input, Input::Press(_) | Input::Adjust(..))
                || current.borrow().as_ref().is_some_and(|d| d.capture == id)
            {
                listener(&(id, input), w, cx);
            }
        });
        let (border, accent) = (self.palette.border, self.palette.accent);
        #[cfg(feature = "gpui-test")]
        let measurement = (Rc::clone(&self.splitter.1), handle.key.clone());
        let keyboard_dispatch = dispatch.clone();
        let handle = canvas(
            move |bounds, w, cx| {
                let (hit, preview) = handle.prepaint(bounds, &mut state.borrow_mut(), w);
                let hit = hit?;
                let (element, range) = handle.keyboard(bounds, &hit, keyboard_dispatch, w, cx)?;
                Some((hit, preview, element, range))
            },
            move |bounds, prepared, w, cx| {
                let Some((hit, preview, mut element, range)) = prepared else {
                    return;
                };
                element.paint(w, cx);
                #[cfg(not(feature = "gpui-test"))]
                let _ = range;
                #[cfg(feature = "gpui-test")]
                measurement.0.borrow_mut().push((
                    measurement.1,
                    super::logical_rect_of(hit.bounds),
                    range,
                ));
                w.set_cursor_style(
                    if horizontal {
                        CursorStyle::ResizeLeftRight
                    } else {
                        CursorStyle::ResizeUpDown
                    },
                    &hit,
                );
                let color = if focus.is_focused(w) { accent } else { border };
                w.paint_quad(fill(bar(bounds, horizontal, ratio, 2.), color));
                if let Some(r) = preview {
                    w.paint_quad(fill(bar(bounds, horizontal, r, 2.), accent));
                }
                listen(w, hit, bounds, horizontal, dispatch);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        el.relative()
            .on_key_down(cx.listener(|view, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "escape" && view.splitter.0.borrow().is_some() {
                    view.cancel_splitter(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(handle)
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests;
