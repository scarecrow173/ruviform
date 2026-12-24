//! Docked leaves reuse the ordinary Tabs renderer. Collect logical
//! rectangles after layout; paint the preview above all siblings, with
//! no extra interactive element between the pointer and its target.

use super::{
    ComponentKey, Context, InteractiveElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Rc, RefCell, RvfView, Styled,
    Subscription, Window, canvas, div, fill, logical_rect_of, point, px, size,
};
use crate::gpui_driver::dock_drag::{Capture, Route};
use gpui::{Bounds, Div, HitboxBehavior, HitboxId, MouseExitEvent};
use ruviform_ui::dock::{DockTabDragSpec, PaintedDockLeaf, TabDrag};
use ruviform_ui::view::TabsSpec;
use std::cell::Cell;

struct Pending {
    desktop: Option<Rc<Capture>>,
    gesture: TabDrag,
    generation: u64,
    _blur: Subscription,
}

#[derive(Default)]
pub(super) struct TabState {
    #[cfg(feature = "gpui-test")]
    highlight: Rc<Cell<Option<ruviform_ui::LogicalRect>>>,
    route: Option<Rc<Route>>,
    frame: Rc<RefCell<Vec<PaintedDockLeaf>>>,
    pending: Rc<RefCell<Option<Pending>>>,
    rendered: bool,
    capture: Rc<Cell<Option<HitboxId>>>,
}

fn position(p: Point<Pixels>) -> [f64; 2] {
    [f64::from(f32::from(p.x)), f64::from(f32::from(p.y))]
}

impl TabState {
    pub(super) fn begin_frame(&mut self, window: &mut Window) {
        let stale = self
            .pending
            .borrow()
            .as_ref()
            .is_none_or(|p| p.desktop.as_ref().is_some_and(|d| !d.current()));
        if !self.owns_capture(window) || stale {
            self.cancel(window);
        }
        #[cfg(feature = "gpui-test")]
        self.highlight.set(None);
        self.frame.borrow_mut().clear();
        self.rendered = false;
    }

    fn owns_capture(&self, window: &Window) -> bool {
        self.capture.get().is_some() && self.capture.get() == window.captured_hitbox()
    }

    fn cancel(&self, window: &mut Window) -> bool {
        if self.owns_capture(window) {
            window.release_pointer();
        }
        self.pending.borrow_mut().take().is_some()
    }

    // update_spec has no Window. Clear the input authority now, and
    // release our capture (if still ours) on the ensuing repaint.
    pub(super) fn invalidate(&self) {
        if let Some(route) = &self.route {
            route.cancel();
        }
        self.pending.borrow_mut().take();
        self.frame.borrow_mut().clear();
    }

    pub(super) fn measure(
        &mut self,
        tabs: &TabsSpec,
        drag: &DockTabDragSpec,
        header: Div,
        content: gpui::AnyElement,
    ) -> Div {
        self.rendered = true;
        let headers = Rc::new(RefCell::new(Vec::new()));
        let output = headers.clone();
        let header = header
            .flex_none()
            // Reserve focus chrome so focusing a tab doesn't move the hit target.
            .border_1()
            .overflow_hidden()
            .on_children_prepainted(move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                *output.borrow_mut() = bounds
                    .into_iter()
                    .map(|b| logical_rect_of(b.intersect(&clip)))
                    .collect();
            });
        let header = super::accessibility::component(
            header,
            &tabs.key,
            &tabs.a11y,
            gpui::Role::TabList,
            None,
        );
        let frame = self.frame.clone();
        let binding = drag.clone();
        let key = tabs.key.clone();
        let target = tabs.selection.as_ref().map(|s| s.target.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .debug_selector(|| format!("{}-dock-body", tabs.key))
                    .child(content),
            )
            .on_children_prepainted(move |bounds, window, _| {
                let ([strip, body], Some(target)) = (bounds.as_slice(), target.as_ref()) else {
                    return;
                };
                let clip = window.content_mask().bounds;
                if let Some(leaf) = PaintedDockLeaf::measured(
                    &key,
                    target,
                    &binding,
                    logical_rect_of(strip.intersect(&clip)),
                    std::mem::take(&mut *headers.borrow_mut()),
                    logical_rect_of(body.intersect(&clip)),
                ) {
                    frame.borrow_mut().push(leaf);
                }
            })
    }
}

impl RvfView {
    pub(crate) fn bind_dock_route(&mut self, route: Route) {
        self.tab_drag.route = Some(Rc::new(route));
    }

    pub(crate) fn owns_desktop_capture(&self, window: &Window) -> bool {
        self.tab_drag.owns_capture(window)
            && self
                .tab_drag
                .pending
                .borrow()
                .as_ref()
                .and_then(|p| p.desktop.as_ref())
                .is_some_and(|d| d.current())
    }

    #[cfg(feature = "gpui-test")]
    pub(crate) fn painted_dock_highlight(&self) -> Option<ruviform_ui::LogicalRect> {
        self.tab_drag.highlight.get()
    }

    #[cfg(feature = "gpui-test")]
    pub(crate) fn painted_dock_leaves(&self) -> Vec<PaintedDockLeaf> {
        self.tab_drag.frame.borrow().clone()
    }

    pub(super) fn cancel_tab_drag(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_drag.cancel(window) {
            cx.notify();
        }
    }

    pub(super) fn press_dock_tab(
        &mut self,
        key: &ComponentKey,
        index: usize,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_drag.cancel(window);
        let Some(hit) = self.tab_drag.capture.get() else {
            return;
        };
        if window.captured_hitbox().is_some() {
            return;
        }
        let Some(gesture) = TabDrag::begin(
            &self.tab_drag.frame.borrow(),
            key,
            index,
            position(ev.position),
        ) else {
            return;
        };
        let focus = self.tab_focus(key, cx);
        window.capture_pointer(hit);
        let blur = cx.on_blur(&focus, window, |this, window, cx| {
            if this.tab_drag.cancel(window) {
                cx.notify();
            }
        });
        *self.tab_drag.pending.borrow_mut() = Some(Pending {
            desktop: self.tab_drag.route.as_ref().and_then(|r| r.start()),
            gesture,
            generation: self.host.generation(),
            _blur: blur,
        });
        cx.notify();
    }

    fn drag_tab(&self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = Bounds::new(Point::default(), window.viewport_size());
        let mut pending = self.tab_drag.pending.borrow_mut();
        let Some(active) = pending.as_mut() else {
            return;
        };
        if self.tab_drag.owns_capture(window) {
            cx.stop_propagation();
        }
        let outside = !viewport.contains(&ev.position);
        if !self.tab_drag.owns_capture(window)
            || active.generation != self.host.generation()
            || ev.pressed_button != Some(MouseButton::Left)
            || active.desktop.as_ref().map_or(outside, |d| !d.current())
            || !active
                .gesture
                .advance(&self.tab_drag.frame.borrow(), position(ev.position))
        {
            drop(pending);
            self.tab_drag.cancel(window);
        } else if let Some(d) = &active.desktop {
            d.advance(&active.gesture, outside, position(ev.position));
        }
        cx.notify();
    }

    fn release_tab(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.tab_drag.pending.borrow_mut().take() else {
            return;
        };
        if !self.tab_drag.owns_capture(window) {
            cx.notify();
            return;
        }
        window.release_pointer();
        cx.stop_propagation();
        if active.generation != self.host.generation() {
            cx.notify();
            return;
        }
        if let Some(d) = &active.desktop {
            if !d.current() {
                cx.notify();
                return;
            }
            if !Bounds::new(Point::default(), window.viewport_size()).contains(&ev.position) {
                d.release(&active.gesture, position(ev.position));
                cx.notify();
                return;
            }
        }
        let _ = active.gesture.release(
            &self.tab_drag.frame.borrow(),
            position(ev.position),
            &mut self.host,
            active.generation,
        );
        self.flush_events(cx);
    }

    pub(super) fn tab_overlay(&self, root: Div, window: &mut Window, cx: &Context<Self>) -> Div {
        if !self.tab_drag.rendered {
            self.tab_drag.cancel(window);
            return root;
        }
        let route = self.tab_drag.route.clone();
        if let Some(r) = &route {
            let size = window.viewport_size();
            r.register(
                &self.tab_drag.frame,
                [
                    f64::from(f32::from(size.width)),
                    f64::from(f32::from(size.height)),
                ],
                self.host.has_native_slot(),
            );
        }
        let pending = self.tab_drag.pending.clone();
        let capture = self.tab_drag.capture.clone();
        let frame = self.tab_drag.frame.clone();
        #[cfg(feature = "gpui-test")]
        let highlight = self.tab_drag.highlight.clone();
        let accent = self.palette.accent;
        // Capture even a release over a child control or outside the
        // window. Other clients require explicit geometry and capture.
        let move_tab = cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
            this.drag_tab(ev, window, cx);
        });
        let release =
            cx.listener(|this, ev: &MouseUpEvent, window, cx| this.release_tab(ev, window, cx));
        let exit = cx.listener(|this, _: &MouseExitEvent, window, cx| {
            if this.owns_desktop_capture(window) {
                return;
            }
            if this.tab_drag.cancel(window) {
                cx.notify();
            }
        });
        let overlay = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal).id,
            move |_, id, window, _| {
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture() {
                        move_tab(e, window, cx);
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        release(e, window, cx);
                    }
                });
                window.on_mouse_event(move |e: &MouseExitEvent, phase, window, cx| {
                    if phase.capture() {
                        exit(e, window, cx);
                    }
                });
                if let Some(r) = route.as_ref().and_then(|r| r.highlight(&frame.borrow())) {
                    paint(window, r, accent.opacity(0.45));
                    #[cfg(feature = "gpui-test")]
                    highlight.set(Some(r));
                }
                let previous = capture.replace(Some(id));
                let mut active = pending.borrow_mut();
                let Some(gesture) = active.as_ref().map(|p| &p.gesture) else {
                    return;
                };
                if previous.is_none() || previous != window.captured_hitbox() {
                    *active = None;
                    return;
                }
                if !gesture.current(&frame.borrow()) {
                    window.release_pointer();
                    *active = None;
                    return;
                }
                window.capture_pointer(id);
                if let Some(r) = gesture.preview() {
                    paint(window, r, accent.opacity(0.45));
                }
            },
        )
        .absolute()
        .size_full();
        root.capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape"
                && let Some(route) = &this.tab_drag.route
            {
                route.cancel();
            }
            if this.tab_drag.cancel(window) {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
                cx.notify();
            }
        }))
        .child(overlay)
    }
}

fn paint(window: &mut Window, r: ruviform_ui::LogicalRect, color: gpui::Hsla) {
    // Rectangles originated as GPUI f32 logical pixels.
    #[expect(clippy::cast_possible_truncation)]
    let bounds = Bounds::new(
        point(px(r.x as f32), px(r.y as f32)),
        size(px(r.width as f32), px(r.height as f32)),
    );
    window.paint_quad(fill(bounds, color));
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests;
