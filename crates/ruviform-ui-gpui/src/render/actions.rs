//! A single tab stop per command surface; the row cursor is deliberately
//! separate from the host's optimistic selection and receipt state.
use super::{
    ButtonSpec, ComponentKey, Context, FocusHandle, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, RvfView, Styled, Subscription,
    TableSpec, Window, div, px, table_plan,
};
use gpui::{AccessibleAction, Role, StatefulInteractiveElement};

use super::accessibility;

pub(super) struct ActionFocus {
    pub(super) focus: FocusHandle,
    pub(super) cursor: Option<usize>,
    pub(super) visible: bool,
    scroll: gpui::ScrollHandle,
    _blur: Subscription,
    _focus: Subscription,
}

impl RvfView {
    fn action_handle(
        &mut self,
        key: &ComponentKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let entry = self.actions.entry(key.clone()).or_insert_with(|| {
            let focus = cx.focus_handle().tab_stop(true);
            let key = key.clone();
            let entering = key.clone();
            let on_focus = cx.on_focus(&focus, window, move |this, _, cx| {
                if let Some(state) = this.actions.get(&entering) {
                    if let Some(index) = this.host.observe(&entering).and_then(|s| s.selected) {
                        state.scroll.scroll_to_item(index + 1);
                    }
                    cx.notify();
                }
            });
            let blur = cx.on_blur(&focus, window, move |this, _, cx| {
                if let Some(state) = this.actions.get_mut(&key) {
                    state.cursor = None;
                    cx.notify();
                }
            });
            ActionFocus {
                focus,
                cursor: None,
                visible: true,
                scroll: gpui::ScrollHandle::new(),
                _blur: blur,
                _focus: on_focus,
            }
        });
        entry.visible = true;
        entry.focus.clone()
    }

    fn action_key(
        &mut self,
        key: &ComponentKey,
        rows: Option<usize>,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.actions.get_mut(key) else {
            return;
        };
        if ev.keystroke.modifiers.modified()
            || !state.focus.is_focused(window)
            || self.host.input_enabled(key) != Some(true)
        {
            return;
        }
        let name = ev.keystroke.key.as_str();
        let invoke = matches!(name, "enter" | "space");
        if let Some(count) = rows {
            if count == 0 {
                return;
            }
            let selected = self.host.observe(key).and_then(|s| s.selected);
            let current = state
                .cursor
                .or(selected)
                .filter(|i| *i < count)
                .unwrap_or(0);
            let next = match name {
                "up" => current.saturating_sub(1),
                "down" => (current + 1).min(count - 1),
                "home" => 0,
                "end" => count - 1,
                _ if invoke => current,
                _ => return,
            };
            cx.stop_propagation();
            state.cursor = Some(next);
            state.scroll.scroll_to_item(next + 1); // child zero is the header
            cx.notify();
            if invoke && !ev.is_held {
                self.select_row(key, next, cx);
            }
        } else if invoke {
            cx.stop_propagation();
            if !ev.is_held {
                self.invoke(key, cx);
            }
        }
    }

    pub(super) fn table_element(
        &mut self,
        spec: &TableSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette.clone();
        let plan = table_plan(spec);
        let selected = self.host.observe(&spec.key).and_then(|s| s.selected);
        let count = plan.rows.len();
        let focus = (spec.selection.is_some() && count > 0)
            .then(|| self.action_handle(&spec.key, window, cx));
        let columns = spec.columns.len();
        let row = move |index: usize, cells: Vec<Option<String>>, color: Hsla, header: bool| {
            div()
                .id(("row", index))
                .role(Role::Row)
                .aria_row_index(index)
                .flex()
                .flex_row()
                .flex_shrink_0()
                .border_b_1()
                .border_color(palette.border)
                .children(cells.into_iter().enumerate().map(|(column, cell)| {
                    let mut child = div()
                        .id(("cell", column))
                        .role(if header {
                            Role::ColumnHeader
                        } else {
                            Role::Cell
                        })
                        .aria_column_index(column)
                        .flex_grow(1.0)
                        .px(px(palette.space_sm))
                        .text_color(color);
                    if let Some(cell) = cell {
                        child = child.aria_value(cell.clone()).child(cell);
                    }
                    child
                }))
        };
        let mut body = accessibility::component(div(), &spec.key, &spec.a11y, Role::Table, None)
            .aria_row_count(count + 1)
            .aria_column_count(columns)
            .flex()
            .flex_col()
            .child(row(
                0,
                plan.header.into_iter().map(Some).collect(),
                self.palette.text_dim,
                true,
            ));
        let mut cursor = None;
        if let Some(handle) = &focus {
            let key = spec.key.clone();
            if handle.is_focused(window) {
                cursor = self.actions[&key]
                    .cursor
                    .or(selected)
                    .filter(|i| *i < count)
                    .or(Some(0));
            }
            body = body
                .track_focus(handle)
                .tab_stop(true)
                .on_key_down(cx.listener(move |this, ev, w, cx| {
                    this.action_key(&key, Some(count), ev, w, cx);
                }));
        }
        for (index, cells) in plan.rows.into_iter().enumerate() {
            let mut line = row(index + 1, cells, self.palette.text_primary, false);
            if let Some(handle) = &focus {
                let key = spec.key.clone();
                let handle = handle.clone();
                line = line.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev: &MouseDownEvent, w, cx| {
                        w.focus(&handle, cx);
                        if let Some(state) = this.actions.get_mut(&key) {
                            state.cursor = Some(index);
                        }
                        this.select_row(&key, index, cx);
                    }),
                );
                let entity = cx.entity().downgrade();
                let action_key = spec.key.clone();
                line = line.aria_selected(selected == Some(index)).on_a11y_action(
                    AccessibleAction::Click,
                    move |_, _, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.select_row(&action_key, index, cx);
                        });
                    },
                );
                if selected == Some(index) {
                    line = line.bg(self.palette.surface_raised);
                }
                if cursor == Some(index) {
                    line = line.relative().child(
                        div()
                            .absolute()
                            .size_full()
                            .border_1()
                            .border_color(self.palette.accent),
                    );
                }
            }
            body = body.child(line);
        }
        if focus.is_some() {
            let state = &self.actions[&spec.key];
            body.max_h(window.viewport_size().height)
                .overflow_y_scroll()
                .track_scroll(&state.scroll)
                .into_any_element()
        } else {
            body.into_any_element()
        }
    }

    pub(super) fn button_element(
        &mut self,
        spec: &ButtonSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = spec.key.clone();
        let kb = key.clone();
        let focus = self.action_handle(&key, window, cx);
        let accent = self.palette.accent;
        let element =
            accessibility::component(div(), &key, &spec.a11y, Role::Button, Some(&spec.label));
        let element = if self.host.input_enabled(&key) == Some(true) {
            let entity = cx.entity().downgrade();
            let action_key = key.clone();
            element.on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                let _ = entity.update(cx, |this, cx| this.invoke(&action_key, cx));
            })
        } else {
            element
        };
        element
            .px(px(self.palette.space_md))
            .py(px(self.palette.space_sm))
            .bg(self.palette.surface_raised)
            .border_1()
            .border_color(self.palette.border)
            .text_color(self.palette.text_primary)
            .track_focus(&focus)
            .tab_stop(true)
            .focus(move |s| s.border_color(accent))
            .child(spec.label.clone())
            .on_key_down(cx.listener(move |this, ev, w, cx| this.action_key(&kb, None, ev, w, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _ev: &MouseDownEvent, w, cx| {
                    w.focus(&focus, cx);
                    this.invoke(&key, cx);
                }),
            )
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests {
    use super::super::{Rc, ViewHost, ViewPalette};
    use super::*;
    use gpui::{Keystroke, TestAppContext};
    use ruviform_ui::dock::ViewInstanceId;
    use ruviform_ui::view::AttachEpoch;

    #[gpui::test]
    fn held_activation_never_reissues_a_command(cx: &mut TestAppContext) {
        let fx: serde_json::Value = serde_json::from_str(include_str!(
            "../../../ruviform-ui-test/fixtures/driver-lab/parity/selection-command.json"
        ))
        .unwrap();
        let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
        host.mount(serde_json::from_value(fx["view"].clone()).unwrap())
            .unwrap();
        host.drain_events();
        let count = Rc::new(std::cell::Cell::new(0));
        let sink = count.clone();
        let (view, cx) = cx.add_window_view(|_, _| {
            RvfView::new(host, ViewPalette::fallback(), move |_| {
                sink.set(sink.get() + 1);
            })
        });
        cx.run_until_parked();
        for (n, key) in ["jobs", "run"].into_iter().enumerate() {
            let key = ComponentKey::from(key);
            cx.update(|w, app| {
                let handle = view.read(app).actions[&key].focus.clone();
                w.focus(&handle, app);
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert_eq!(count.get(), n + 1);
            cx.update(|w, app| {
                view.update(app, |v, cx| {
                    v.action_key(
                        &key,
                        (n == 0).then_some(3),
                        &KeyDownEvent {
                            keystroke: Keystroke::parse("enter").unwrap(),
                            is_held: true,
                            prefer_character_input: false,
                        },
                        w,
                        cx,
                    );
                });
            });
            cx.run_until_parked();
            assert_eq!(count.get(), n + 1);
        }
    }
}
