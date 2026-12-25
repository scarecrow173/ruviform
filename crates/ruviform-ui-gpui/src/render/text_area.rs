//! Multiline text is owned by `ViewHost`. Only IME presentation state,
//! shaped glyph metrics and focus live in a particular window.
mod paint;
use super::{
    App, Bounds, ComponentKey, Context, FocusHandle, InteractiveElement, KeyDownEvent, Modifiers,
    MouseButton, MouseMoveEvent, ParentElement, Pixels, Point, Range, RvfView, Styled,
    Subscription, UTF16Selection, ViewHost, Window, canvas, div, px,
};
use crate::painted::PaintedBoundsStore;
use gpui::{ElementInputHandler, IntoElement, MouseDownEvent, ScrollDelta, ScrollEvent};
use paint::Viewport;
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::text_edit::{EditOp, TextAreaSpec, TextDraft, TextSelection};
use ruviform_ui::view::AttachEpoch;
use std::{borrow::Cow, cell::RefCell, rc::Rc};

fn area_scroll_delta(
    bounds: &PaintedBoundsStore,
    key: &ComponentKey,
    delta: ScrollDelta,
    line_height: Pixels,
) -> Option<Point<Pixels>> {
    // Scrolling clears shaped rows, but the painted canvas still sizes later page events.
    let viewport_size = match delta {
        ScrollDelta::Pages(_) => bounds.bounds_of(key)?.size,
        ScrollDelta::Pixels(_) | ScrollDelta::Lines(_) => gpui::Size::default(),
    };
    Some(delta.pixel_delta(line_height, viewport_size))
}

/// Exactly representable offsets only. Rounding would split a surrogate
/// or mutate the wrong byte range when an upstream cursor is invalid.
fn convert(text: &str, offset: usize, to_utf16: bool) -> Option<usize> {
    let mut units = 0;
    for (bytes, ch) in text.char_indices() {
        if offset == if to_utf16 { bytes } else { units } {
            return Some(if to_utf16 { units } else { bytes });
        }
        units += ch.len_utf16();
    }
    if to_utf16 {
        (offset == text.len()).then_some(units)
    } else {
        (offset == units).then_some(text.len())
    }
}
fn convert_range(text: &str, r: Range<usize>, to_utf16: bool) -> Option<Range<usize>> {
    if r.start > r.end {
        return None;
    }
    Some(convert(text, r.start, to_utf16)?..convert(text, r.end, to_utf16)?)
}

#[derive(Clone)]
struct Mark {
    source: Range<usize>,
    text: String,
    selected: Range<usize>,
}
impl Mark {
    fn range(&self) -> Range<usize> {
        self.source.start..self.source.start + self.text.len()
    }
}
struct Presentation<'a> {
    text: Cow<'a, str>,
    selection: TextSelection,
    marked: Option<Range<usize>>,
}
impl Presentation<'_> {
    fn selection_utf16(&self) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: convert_range(&self.text, self.selection.range(), true)?,
            reversed: self.selection.head < self.selection.anchor,
        })
    }
}

pub(super) struct Area {
    focus: FocusHandle,
    _blur: Subscription,
    view: ViewInstanceId,
    epoch: AttachEpoch,
    generation: u64,
    doc: String,
    revision: u64,
    mark: Option<Mark>,
    #[cfg(feature = "real-scenario")]
    marked_updates: u64,
    pub(super) visible: bool,
    dragging: bool,
    viewport: Rc<RefCell<Viewport>>,
}
impl Area {
    fn valid(&self, host: &ViewHost, key: &ComponentKey) -> bool {
        self.view == host.view_id()
            && self.epoch == host.attach_epoch()
            && self.generation == host.generation()
            && host
                .text_draft(key)
                .is_some_and(|d| d.document_id() == self.doc && d.revision() == self.revision)
    }
    pub(super) fn cancel(&mut self) -> bool {
        self.dragging = false;
        if self.mark.take().is_some() {
            self.viewport.borrow_mut().invalidate();
            true
        } else {
            false
        }
    }
    fn display<'a>(&self, draft: &'a TextDraft) -> Presentation<'a> {
        let Some(mark) = &self.mark else {
            return Presentation {
                text: Cow::Borrowed(draft.text()),
                selection: draft.selection(),
                marked: None,
            };
        };
        let mut text = draft.text().to_owned();
        text.replace_range(mark.source.clone(), &mark.text);
        let selection = TextSelection {
            anchor: mark.source.start + mark.selected.start,
            head: mark.source.start + mark.selected.end,
        };
        Presentation {
            text: Cow::Owned(text),
            selection,
            marked: Some(mark.range()),
        }
    }
    // Platform ranges refer to the display, not to the underlying document.
    // An explicit edit can cover a larger range than the current mark. Reject
    // partial intersections with a transient replacement rather than guessing
    // which original bytes to replace.
    fn replacement(
        &self,
        draft: &TextDraft,
        explicit: Option<Range<usize>>,
    ) -> Option<Range<usize>> {
        let Some(r) = explicit else {
            return Some(
                self.mark
                    .as_ref()
                    .map_or_else(|| draft.selection().range(), |m| m.source.clone()),
            );
        };
        let mut r = convert_range(&self.display(draft).text, r, false)?;
        if let Some(mark) = &self.mark {
            let active = mark.range();
            if r.start <= active.start && r.end >= active.end {
                r.end = r.end - active.end + mark.source.end;
            } else if r.start >= active.end {
                r = (r.start - active.end + mark.source.end)
                    ..(r.end - active.end + mark.source.end);
            } else if r.end > active.start {
                return None;
            }
        }
        Some(r)
    }
}

impl RvfView {
    #[cfg(feature = "real-scenario")]
    pub(crate) fn area_observation(
        &self,
        key: &ComponentKey,
    ) -> Option<crate::TextAreaObservation> {
        let area = self.areas.get(key)?;
        if !area.valid(&self.host, key) {
            return None;
        }
        let d = self.host.text_draft(key)?;
        Some(crate::TextAreaObservation {
            text: d.text().to_owned(),
            selection: d.selection(),
            marked_updates: area.marked_updates,
            composing: area.mark.is_some(),
            painted: area.viewport.borrow().painted(),
        })
    }
    pub(super) fn reconcile_areas(&mut self) {
        self.areas.retain(|key, a| {
            if !a.valid(&self.host, key) {
                return false;
            }
            if self.host.input_enabled(key) != Some(true) {
                a.cancel();
            }
            true
        });
    }
    pub(super) fn focused_area(&self, window: &Window) -> Option<&ComponentKey> {
        self.areas
            .iter()
            .find(|(key, a)| a.focus.is_focused(window) && a.valid(&self.host, key))
            .map(|(key, _)| key)
    }
    fn presentation(&self, key: &ComponentKey) -> Option<Presentation<'_>> {
        let a = self.areas.get(key)?;
        if !a.valid(&self.host, key) {
            return None;
        }
        Some(a.display(self.host.text_draft(key)?))
    }
    pub(super) fn area_selection(&self, window: &Window) -> Option<UTF16Selection> {
        self.presentation(self.focused_area(window)?)?
            .selection_utf16()
    }
    pub(super) fn area_mark(&self, window: &Window) -> Option<Range<usize>> {
        let p = self.presentation(self.focused_area(window)?)?;
        convert_range(&p.text, p.marked?, true)
    }
    pub(super) fn area_text(&self, window: &Window, r: Range<usize>) -> Option<String> {
        let p = self.presentation(self.focused_area(window)?)?;
        p.text
            .get(convert_range(&p.text, r, false)?)
            .map(str::to_owned)
    }
    pub(super) fn area_bounds(&self, window: &Window, r: Range<usize>) -> Option<Bounds<Pixels>> {
        let key = self.focused_area(window)?;
        let bytes = convert_range(&self.presentation(key)?.text, r, false)?;
        self.areas.get(key)?.viewport.borrow().bounds(bytes, window)
    }
    pub(super) fn area_index(&self, window: &Window, p: Point<Pixels>) -> Option<usize> {
        let key = self.focused_area(window)?;
        let byte = self.areas.get(key)?.viewport.borrow().byte_at(p, window)?;
        convert(&self.presentation(key)?.text, byte, true)
    }
    fn area_edit(&mut self, key: &ComponentKey, op: EditOp, cx: &mut Context<Self>) {
        let Some(a) = self.areas.get_mut(key) else {
            return;
        };
        if !a.valid(&self.host, key)
            || self
                .host
                .edit_text(a.generation, key, a.revision, op)
                .is_err()
        {
            return;
        }
        a.mark = None;
        a.viewport.borrow_mut().invalidate();
        self.flush_events(cx);
    }
    pub(super) fn area_replace(
        &mut self,
        window: &Window,
        r: Option<Range<usize>>,
        text: &str,
        marked: bool,
        relative: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.focused_area(window).cloned() else {
            return;
        };
        if self.host.input_enabled(&key) != Some(true) {
            return;
        }
        let Some(d) = self.host.text_draft(&key) else {
            return;
        };
        let Some(a) = self.areas.get_mut(&key) else {
            return;
        };
        // rf2 Windows forwards WM_IME_COMPOSITION(lParam=0) as None + "".
        // It must cancel, not replace a selected range with an empty string.
        if r.is_none() && text.is_empty() {
            if a.cancel() {
                cx.notify();
            }
            return;
        }
        let Some(source) = a.replacement(d, r) else {
            return;
        };
        if (d.text().len() - source.len())
            .checked_add(text.len())
            .is_none_or(|n| n > d.max_bytes())
        {
            return;
        }
        if marked {
            let selected = if let Some(r) = relative {
                let Some(bytes) = convert_range(text, r, false) else {
                    return;
                };
                bytes
            } else {
                text.len()..text.len()
            };
            #[cfg(feature = "real-scenario")]
            {
                a.marked_updates = a.marked_updates.saturating_add(1);
            }
            a.mark = Some(Mark {
                source,
                text: text.into(),
                selected,
            });
            a.viewport.borrow_mut().invalidate();
            cx.notify();
        } else {
            self.area_edit(
                &key,
                EditOp::ReplaceRange(
                    TextSelection {
                        anchor: source.start,
                        head: source.end,
                    },
                    text.into(),
                ),
                cx,
            );
        }
    }
    pub(super) fn area_unmark(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(key) = self.focused_area(window).cloned() else {
            return;
        };
        if let Some(m) = self.areas.get(&key).and_then(|a| a.mark.clone()) {
            self.area_edit(
                &key,
                EditOp::ReplaceRange(
                    TextSelection {
                        anchor: m.source.start,
                        head: m.source.end,
                    },
                    m.text,
                ),
                cx,
            );
        }
    }
}

fn movement(text: &str, head: usize, key: &str) -> Option<usize> {
    let start = text[..head].rfind('\n').map_or(0, |i| i + 1);
    let end = text[head..].find('\n').map_or(text.len(), |i| head + i);
    let column = || text[start..head].chars().count();
    let at = |line: &str, i: usize| {
        line.char_indices()
            .nth(i)
            .map_or(line.len(), |(key, _)| key)
    };
    Some(match key {
        "left" => text[..head]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i),
        "right" => head + text[head..].chars().next().map_or(0, char::len_utf8),
        "home" => start,
        "end" => end,
        "up" if start > 0 => {
            let prev = text[..start - 1].rsplit('\n').next().unwrap_or_default();
            start - 1 - prev.len() + at(prev, column())
        }
        "down" if end < text.len() => {
            let next = text[end + 1..].split('\n').next().unwrap_or_default();
            end + 1 + at(next, column())
        }
        "up" | "down" => head,
        _ => return None,
    })
}
fn operation(d: &TextDraft, key: &str, m: Modifiers) -> Option<EditOp> {
    let sel = d.selection();
    let text = d.text();
    if m.alt || m.platform || m.function {
        return None;
    }
    if m.control {
        return match key {
            "enter" if !m.shift => Some(EditOp::Commit),
            "z" if !m.shift => Some(EditOp::Undo),
            "y" | "z" => Some(EditOp::Redo),
            "a" => Some(EditOp::Select(TextSelection {
                anchor: 0,
                head: text.len(),
            })),
            _ => None,
        };
    }
    if let Some(mut head) = movement(text, sel.head, key) {
        if !m.shift && sel.anchor != sel.head {
            if key == "left" {
                head = sel.range().start;
            }
            if key == "right" {
                head = sel.range().end;
            }
        }
        return Some(EditOp::Select(TextSelection {
            anchor: if m.shift { sel.anchor } else { head },
            head,
        }));
    }
    match key {
        "enter" => Some(EditOp::ReplaceSelection("\n".into())),
        "backspace" | "delete" => {
            let mut range = sel;
            if sel.anchor == sel.head {
                range.head = movement(
                    text,
                    sel.head,
                    if key == "backspace" { "left" } else { "right" },
                )?;
            }
            Some(EditOp::ReplaceRange(range, String::new()))
        }
        _ => None,
    }
}
impl RvfView {
    fn area_key_down(
        &mut self,
        key: &ComponentKey,
        ev: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused_area(window) != Some(key) {
            return;
        }
        let stroke = ev.keystroke.key.as_str();
        let Some(a) = self.areas.get_mut(key) else {
            return;
        };
        if a.mark.is_some() {
            if stroke == "escape" {
                a.cancel();
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let Some(d) = self.host.text_draft(key) else {
            return;
        };
        if let Some(op) = operation(d, stroke, ev.keystroke.modifiers) {
            cx.stop_propagation();
            if !ev.is_held || !matches!(op, EditOp::Commit) {
                self.area_edit(key, op, cx);
            }
        }
    }
    fn area_pointer(
        &mut self,
        key: &ComponentKey,
        p: Point<Pixels>,
        extend: bool,
        drag: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused_area(window) != Some(key) {
            return;
        }
        let Some(a) = self.areas.get_mut(key) else {
            return;
        };
        if drag && !a.dragging {
            return;
        }
        if a.mark.is_some() {
            a.cancel();
            cx.notify();
            return;
        }
        let Some(head) = a.viewport.borrow().byte_at(p, window) else {
            return;
        };
        let Some(d) = self.host.text_draft(key) else {
            return;
        };
        let anchor = if extend { d.selection().anchor } else { head };
        a.dragging = true;
        self.area_edit(key, EditOp::Select(TextSelection { anchor, head }), cx);
    }
    fn install_area(
        &mut self,
        key: &ComponentKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<FocusHandle> {
        let d = self.host.text_draft(key)?;
        let area = self.areas.entry(key.clone()).or_insert_with(|| {
            let focus = cx.focus_handle().tab_stop(true);
            let key = key.clone();
            let blur = cx.on_blur(&focus, window, move |view, _, cx| {
                if view.areas.get_mut(&key).is_some_and(Area::cancel) {
                    cx.notify();
                }
            });
            Area {
                focus,
                _blur: blur,
                doc: d.document_id().to_owned(),
                revision: d.revision(),
                epoch: self.host.attach_epoch(),
                generation: self.host.generation(),
                view: self.host.view_id(),
                mark: None,
                #[cfg(feature = "real-scenario")]
                marked_updates: 0,
                visible: true,
                dragging: false,
                viewport: Rc::default(),
            }
        });
        // The previous focus path may vanish between paints (e.g. a hidden tab).
        if !area.focus.is_focused(window) {
            area.cancel();
        }
        area.visible = true;
        Some(area.focus.clone())
    }

    fn accessible_area(&self, spec: &TextAreaSpec) -> gpui::Stateful<gpui::Div> {
        let input = super::accessibility::component(
            div(),
            &spec.key,
            &spec.a11y,
            gpui::Role::TextInput,
            Some(&spec.label),
        );
        if let Some(presentation) = self.presentation(&spec.key) {
            use gpui::StatefulInteractiveElement as _;
            input.aria_value(presentation.text.into_owned())
        } else {
            input
        }
    }

    fn scroll_area(
        &self,
        key: &ComponentKey,
        ev: &ScrollEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(area) = self.areas.get(key)
            && let Some(delta) =
                area_scroll_delta(&self.bounds.borrow(), key, ev.delta, window.line_height())
        {
            area.viewport.borrow_mut().scroll(delta);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn area_element(
        &mut self,
        spec: &TextAreaSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = spec.key.clone();
        let Some(focus) = self.install_area(&key, window, cx) else {
            return div();
        };
        let entity = cx.entity();
        let canvas_focus = focus.clone();
        let palette = self.palette.clone();
        let record = self.record_bounds(key.clone());
        let paint_key = key.clone();
        let layer = canvas(record, move |bounds, (), window, cx| {
            window.handle_input(
                &canvas_focus,
                ElementInputHandler::new(bounds, entity.clone()),
                cx,
            );
            let v = entity.read(cx);
            let Some(a) = v.areas.get(&paint_key).filter(|a| a.focus == canvas_focus) else {
                return;
            };
            let Some(p) = v.presentation(&paint_key) else {
                return;
            };
            let p = Presentation {
                text: Cow::Owned(p.text.into_owned()),
                selection: p.selection,
                marked: p.marked,
            };
            let viewport = Rc::clone(&a.viewport);
            viewport.borrow_mut().draw(
                &p,
                bounds,
                &palette,
                canvas_focus.is_focused(window),
                window,
                cx,
            );
        })
        .size_full();
        let down = key.clone();
        let motion = key.clone();
        let up = key.clone();
        let wheel = key.clone();
        let accent = self.palette.accent;
        let input = self
            .accessible_area(spec)
            .w_full()
            .h(px(112.))
            .overflow_hidden()
            .bg(self.palette.surface_raised)
            .border_1()
            .border_color(self.palette.border)
            .track_focus(&focus)
            .focus(move |s| s.border_color(accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                    if v.areas
                        .get(&down)
                        .is_some_and(|a| a.focus == focus && a.valid(&v.host, &down))
                    {
                        window.focus(&focus, cx);
                        v.area_pointer(&down, ev.position, ev.modifiers.shift, false, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |v, ev: &MouseMoveEvent, window, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    v.area_pointer(&motion, ev.position, true, true, window, cx);
                } else if let Some(a) = v.areas.get_mut(&motion) {
                    a.dragging = false;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |v, _, _, _| {
                    if let Some(a) = v.areas.get_mut(&up) {
                        a.dragging = false;
                    }
                }),
            )
            .on_scroll(cx.listener(move |v, ev: &ScrollEvent, window, cx| {
                v.scroll_area(&wheel, ev, window, cx);
            }))
            .on_key_down(
                cx.listener(move |v, ev, window, cx| v.area_key_down(&key, ev, window, cx)),
            )
            .child(layer);
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(self.palette.space_sm))
            .child(spec.label.clone())
            .child(input)
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests;
