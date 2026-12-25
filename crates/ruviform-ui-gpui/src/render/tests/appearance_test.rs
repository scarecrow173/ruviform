use super::*;
use crate::{AppearanceThemes, GpuiDriver, ViewMount};
use gpui::WindowAppearance::{Dark, Light, VibrantDark, VibrantLight};
use ruviform_ui::behavior::CommandPhase;
use ruviform_ui::{WindowDriver, WindowSpec};

fn theme(accent: &str, body: &serde_json::Value) -> ResolvedTheme {
    let data = json!({
        "$extensions":{"dev.ruviform.dtcg-profile":{"profile":"rvf-dtcg-profile.v1","layer":"product","id":"test","modes":["dark"]}},
        "accent":{"primary":{"$type":"color","$value":accent}},
        "view":{"body":body}
    });
    ThemeResolver::resolve(
        &[TokenDocument::from_json(&data.to_string()).unwrap()],
        "dark",
    )
    .unwrap()
}

fn pair(light: &str, dark: &str) -> AppearanceThemes {
    AppearanceThemes {
        light: theme(light, &json!({})),
        dark: theme(dark, &json!({})),
    }
}

#[test]
fn body_updates_only_declared_fields_and_rejects_the_whole_bad_projection() {
    use gpui::{FontWeight, TextStyle, relative};
    let inherited = TextStyle::default();
    let all = theme(
        "#123456",
        &json!({
            "family":{"$type":"fontFamily","$value":["system-ui","Segoe UI","sans-serif"]},
            "size":{"$type":"dimension","$value":{"value":0.875,"unit":"rem"}},
            "weight":{"$type":"fontWeight","$value":"semi-bold"},
            "lineHeight":{"$type":"number","$value":1.5}
        }),
    );
    let mut root =
        appearance::Body::from_theme(&all)
            .unwrap()
            .apply_with(div(), &inherited, px(16.0), 2.0);
    let style = root.text_style();
    assert_eq!(
        style.font_family.as_ref().map(AsRef::as_ref),
        Some(".SystemUIFont")
    );
    assert_eq!(
        style.font_fallbacks.as_ref().unwrap().fallback_list(),
        ["Segoe UI", "sans-serif"]
    );
    assert_eq!(style.font_weight, Some(FontWeight(600.0)));
    assert_eq!(style.font_size, Some(px(14.0).into()));
    assert_eq!(style.line_height, Some(relative(1.5)));
    let weight = theme(
        "#123456",
        &json!({"weight":{"$type":"fontWeight","$value":400}}),
    );
    let mut root = appearance::Body::from_theme(&weight).unwrap().apply_with(
        div().font_family("existing").text_size(px(20.0)),
        &inherited,
        px(16.0),
        1.0,
    );
    let style = root.text_style();
    assert_eq!(style.font_size, Some(px(20.0).into()));
    assert_eq!(
        style.font_family.as_ref().map(AsRef::as_ref),
        Some("existing")
    );
    assert_eq!(style.font_weight, Some(FontWeight(400.0)));
    let zero = theme(
        "#123456",
        &json!({
            "size":{"$type":"dimension","$value":{"value":0.1,"unit":"px"},"$extensions":{"dev.ruviform.rounding":"floor"}},
            "weight":{"$type":"fontWeight","$value":400}
        }),
    );
    let mut root =
        appearance::Body::from_theme(&zero)
            .unwrap()
            .apply_with(div(), &inherited, px(16.0), 1.0);
    assert_eq!(root.text_style(), &gpui::TextStyleRefinement::default());
    let wrong = theme(
        "#123456",
        &json!({"family":{"$type":"number","$value":125}}),
    );
    assert!(appearance::Body::from_theme(&wrong).is_none());
    assert_ne!(
        ViewPalette::from_theme(&wrong).accent,
        ViewPalette::fallback().accent
    );
}

#[gpui::test]
fn appearance_changes_only_its_window_and_preserves_pending_edits(cx: &mut TestAppContext) {
    let mut driver = GpuiDriver::new();
    let spec = WindowSpec::default();
    let mut host = host_with_fader();
    let mut tree = host.spec().unwrap().clone();
    let ComponentSpec::Panel(panel) = &mut tree.root else {
        unreachable!()
    };
    panel.children.push(selectable_tabs("tabs"));
    panel.children.push(ComponentSpec::Input(InputSpec {
        key: "draft".into(),
        label: "draft".into(),
        target: "ui".into(),
        action: "save".into(),
        param: "text".into(),
        value: ruviform_ui::view::InputValueSpec::Text,
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    }));
    host.update(tree, host.generation()).unwrap();
    let command = commit_on_host(&mut host, "pending");
    host.select_tab(host.generation(), &"tabs".into(), 1)
        .unwrap();
    host.drain_events();
    let pin = (host.attach_epoch(), host.generation());
    let themes = pair("#111111", "#eeeeee");
    let light = ViewPalette::from_theme(&themes.light).accent;
    let dark = ViewPalette::from_theme(&themes.dark).accent;
    let w = driver
        .create_appearance_view_window(&spec, host, themes)
        .unwrap();
    let other = driver
        .create_appearance_view_window(&spec, host_with_fader(), pair("#22ff22", "#bb22bb"))
        .unwrap();
    driver.settle_for_test(cx, |_, _| {});
    let v = driver.view_for_test(cx, w).unwrap();
    let sibling = driver.view_for_test(cx, other).unwrap();
    let initial = sibling.update(cx, |v, _| v.palette.accent);
    let field = ComponentKey::from("draft");
    v.update(cx, |v, _| {
        assert_eq!(v.palette.accent, light);
        v.inputs.get_mut(&field).unwrap().text = "未確定".into();
    });
    for (mode, changed, expected) in [
        (VibrantLight, false, light),
        (Dark, true, dark),
        (VibrantDark, false, dark),
        (Dark, false, dark),
        (Light, true, light),
    ] {
        v.update(cx, |v, cx| {
            assert_eq!(v.apply_appearance(mode), changed);
            if changed {
                assert!(v.bounds.borrow().bounds_of(&field).is_none());
                cx.notify();
            }
        });
        cx.run_until_parked_with_frame();
        v.update(cx, |v, _| {
            assert_eq!(v.palette.accent, expected);
            assert_eq!((v.host.attach_epoch(), v.host.generation()), pin);
            assert_eq!(v.host.observe(&"tabs".into()).unwrap().selected, Some(1));
            assert_eq!(v.inputs[&field].text, "未確定");
            assert!(v.bounds.borrow().bounds_of(&field).is_some());
            assert_eq!(v.host.drain_events().len(), 0);
        });
        assert_eq!(view_phase(&v, cx), CommandPhase::Pending);
        assert_eq!(sibling.update(cx, |v, _| v.palette.accent), initial);
    }
    driver.post_event(w, &Event::result_ok(command, json!({"status":"applied"})));
    driver.settle_for_test(cx, |_, _| {});
    v.update(cx, |_, cx| cx.notify());
    cx.run_until_parked_with_frame();
    assert_eq!(view_phase(&v, cx), CommandPhase::Applied);
    driver.destroy_window(w).unwrap();
    driver.settle_for_test(cx, |_, _| {});
    assert!(driver.view_for_test(cx, w).is_none());
}

#[gpui::test]
fn fixed_and_unstyled_windows_ignore_appearance(cx: &mut TestAppContext) {
    let mut driver = GpuiDriver::new();
    for fixed in [None, Some(theme("#345678", &json!({})))] {
        let window = driver
            .create_view_window(
                &WindowSpec::default(),
                ViewMount {
                    host: host_with_fader(),
                    theme: fixed,
                },
            )
            .unwrap();
        driver.settle_for_test(cx, |_, _| {});
        let view = driver.view_for_test(cx, window).unwrap();
        view.update(cx, |v, _| {
            let before = v.palette.accent;
            assert!(!v.apply_appearance(Dark));
            assert!(!v.apply_appearance(Light));
            assert_eq!(v.palette.accent, before);
        });
    }
}
