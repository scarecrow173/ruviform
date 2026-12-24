//! Map the ordinary renderer's backend-neutral semantics onto real GPUI
//! elements. These nodes reach GPUI's AccessKit platform adapter.
use super::{
    Context, ControlInput, ControlSpec, InputSource, Orientation, RvfView, ValueInput, div,
};
use gpui::{Div, InteractiveElement, Role, Stateful, StatefulInteractiveElement};
use ruviform_ui::view::{A11yRole, A11ySpec, ComponentKey};

fn role(value: A11yRole, fallback: Role) -> Role {
    match value {
        A11yRole::Slider => Role::Slider,
        A11yRole::TabList => Role::TabList,
        A11yRole::Tab => Role::Tab,
        A11yRole::Group => Role::Group,
        A11yRole::Img => Role::Image,
        A11yRole::Switch => Role::Switch,
        A11yRole::Text => Role::Label,
        A11yRole::Table => Role::Table,
        A11yRole::Row => Role::Row,
        A11yRole::ColumnHeader => Role::ColumnHeader,
        A11yRole::Cell => Role::Cell,
        A11yRole::Button => Role::Button,
        A11yRole::TextBox => Role::TextInput,
        A11yRole::SpinButton => Role::SpinButton,
        _ => fallback,
    }
}

pub(super) fn component(
    element: Div,
    key: &ComponentKey,
    spec: &A11ySpec,
    fallback: Role,
    default_label: Option<&str>,
) -> Stateful<Div> {
    let mut element = element
        .id(key.0.clone())
        .accessibility_id(key.0.clone())
        .role(spec.role.map_or(fallback, |value| role(value, fallback)));
    if let Some(label) = spec.label.as_deref().or(default_label) {
        element = element.aria_label(label.to_owned());
    }
    if let Some(text) = &spec.value_text {
        element = element.aria_value(text.clone());
    }
    element
}

pub(super) fn slider(
    view: &RvfView,
    spec: &ControlSpec,
    key: &ComponentKey,
    cx: &mut Context<RvfView>,
) -> Stateful<Div> {
    let (min, max) = spec
        .a11y
        .value_min
        .zip(spec.a11y.value_max)
        .filter(|(min, max)| min.is_finite() && max.is_finite() && min < max)
        .unwrap_or((spec.descriptor.min, spec.descriptor.max));
    let orientation_a11y = match spec.a11y.orientation.unwrap_or(spec.orientation) {
        Orientation::Vertical => gpui::Orientation::Vertical,
        _ => gpui::Orientation::Horizontal,
    };
    let element = component(div(), key, &spec.a11y, gpui::Role::Slider, None)
        .aria_min_numeric_value(min)
        .aria_max_numeric_value(max)
        .aria_orientation(orientation_a11y);
    let element = if let Some(value) = view.host.observe(key).and_then(|s| s.display) {
        element.aria_numeric_value(value.plain)
    } else {
        element
    };
    if view.host.input_enabled(key) == Some(true) {
        let entity = cx.entity().downgrade();
        let command_key = key.clone();
        let element =
            element.on_a11y_action(gpui::AccessibleAction::SetValue, move |data, _, cx| {
                if let Some(gpui::accesskit::ActionData::NumericValue(value)) = data
                    && value.is_finite()
                {
                    let _ = entity.update(cx, |this, cx| {
                        this.input(
                            &command_key,
                            ControlInput::Set {
                                value: ValueInput::Plain(*value),
                                gesture_id: None,
                                source: Some(InputSource::from(InputSource::KEYBOARD)),
                                modifiers: None,
                                seq: None,
                            },
                            cx,
                        );
                    });
                }
            });
        [
            (gpui::AccessibleAction::Increment, 1.0),
            (gpui::AccessibleAction::Decrement, -1.0),
        ]
        .into_iter()
        .fold(element, |element, (action, steps)| {
            let entity = cx.entity().downgrade();
            let key = key.clone();
            element.on_a11y_action(action, move |_, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.input(
                        &key,
                        ControlInput::Adjust {
                            steps,
                            gesture_id: None,
                            source: Some(InputSource::from(InputSource::KEYBOARD)),
                            modifiers: None,
                            seq: None,
                        },
                        cx,
                    );
                });
            })
        })
    } else {
        element
    }
}

pub(super) fn switch(
    view: &RvfView,
    spec: &ControlSpec,
    key: &ComponentKey,
    on: bool,
    cx: &mut Context<RvfView>,
) -> Stateful<Div> {
    let element = component(div(), key, &spec.a11y, gpui::Role::Switch, None).aria_toggled(if on {
        gpui::Toggled::True
    } else {
        gpui::Toggled::False
    });
    if view.host.input_enabled(key) == Some(true) {
        let entity = cx.entity().downgrade();
        let command_key = key.clone();
        element.on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                let next = !this.toggle_on(&command_key);
                this.input(
                    &command_key,
                    ControlInput::Set {
                        value: ValueInput::Normalized(if next { 1.0 } else { 0.0 }),
                        gesture_id: None,
                        source: Some(InputSource::from(InputSource::KEYBOARD)),
                        modifiers: None,
                        seq: None,
                    },
                    cx,
                );
            });
        })
    } else {
        element
    }
}

pub(super) fn input(
    spec: &ruviform_ui::view::InputSpec,
    key: &ComponentKey,
    text: &str,
    cx: &mut Context<RvfView>,
) -> Stateful<Div> {
    let role = if matches!(&spec.value, ruviform_ui::view::InputValueSpec::Text) {
        gpui::Role::TextInput
    } else {
        gpui::Role::SpinButton
    };
    let field =
        component(div(), key, &spec.a11y, role, Some(&spec.label)).aria_value(text.to_owned());
    let entity = cx.entity().downgrade();
    let action_key = key.clone();
    field.on_a11y_action(gpui::AccessibleAction::SetValue, move |data, _, cx| {
        let Some(gpui::accesskit::ActionData::Value(text)) = data else {
            return;
        };
        if !text.is_empty() && text.chars().all(char::is_control) {
            return;
        }
        let _ = entity.update(cx, |this, cx| {
            if this.host.input_enabled(&action_key) == Some(true)
                && let Some(editor) = this.inputs.get_mut(&action_key)
            {
                editor.text.clear();
                editor.marked_start = None;
                editor.replace_suffix(None, text, false);
                cx.notify();
            }
        });
    })
}
