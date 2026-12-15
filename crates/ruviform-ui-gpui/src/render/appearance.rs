//! Window-owned, pre-resolved visual state. Selection never remounts or
//! updates the caller's view model.
use super::{
    Context, ResolvedLength, ResolvedTheme, RvfView, SharedString, Styled, ViewPalette,
    ViewSpacing, Window, project_spacing, px,
};
use crate::AppearanceThemes;
use gpui::{Div, FontFallbacks, FontWeight, Pixels, TextStyle, WindowAppearance, relative};
use ruviform_ui_theme::body_style::BodyStyle;

fn dark(appearance: WindowAppearance) -> bool {
    match appearance {
        WindowAppearance::Light | WindowAppearance::VibrantLight => false,
        WindowAppearance::Dark | WindowAppearance::VibrantDark => true,
    }
}

#[derive(Clone)]
pub(super) struct Body {
    family: Option<(SharedString, FontFallbacks)>,
    weight: Option<FontWeight>,
    size: Option<ResolvedLength>,
    base: f64,
    height: Option<f32>,
}

impl Body {
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn from_theme(theme: &ResolvedTheme) -> Option<Self> {
        let style = BodyStyle::from_theme(theme).ok()??;
        let family = style.family().and_then(|names| {
            let mut names = names.iter().map(|s| {
                if s == "system-ui" {
                    ".SystemUIFont".to_owned()
                } else {
                    s.clone()
                }
            });
            Some((
                SharedString::from(names.next()?),
                FontFallbacks::from_fonts(names.collect()),
            ))
        });
        let height = match style.line_height() {
            None => None,
            Some(n) if n <= f64::from(f32::MAX) && (n as f32) > 0.0 => Some(n as f32),
            Some(_) => return None,
        };
        Some(Self {
            family,
            weight: style.weight().map(|n| FontWeight(f32::from(n))),
            size: style.size(),
            base: theme.scale().rem_base_px,
            height,
        })
    }

    pub(super) fn apply(&self, root: Div, window: &Window) -> Div {
        self.apply_with(
            root,
            &window.text_style(),
            window.rem_size(),
            f64::from(window.scale_factor()),
        )
    }

    pub(super) fn apply_with(
        &self,
        mut root: Div,
        inherited: &TextStyle,
        rem: Pixels,
        scale: f64,
    ) -> Div {
        // Compute exactly the values GPUI uses for layout, including the
        // existing root style and inherited values for any absent override.
        // Do not reassign inherited values or write any field on rejection.
        let size = match self.size {
            Some(len) => {
                let Some(size) = project_spacing(len, self.base, scale).map(px) else {
                    return root;
                };
                Some(size)
            }
            None => None,
        };
        let height = self.height.map(relative);
        let current = root.text_style();
        let font_size = size
            .map(Into::into)
            .or(current.font_size)
            .unwrap_or(inherited.font_size)
            .to_pixels(rem);
        let line_height = height
            .or(current.line_height)
            .unwrap_or(inherited.line_height)
            .to_pixels(font_size.into(), rem);
        let positive_and_finite = |value: Pixels| {
            let value = f32::from(value);
            value.is_finite() && value > 0.0
        };
        if !positive_and_finite(font_size) || !positive_and_finite(line_height) {
            return root;
        }
        if let Some(size) = size {
            root = root.text_size(size);
        }
        if let Some((first, rest)) = &self.family {
            root = root.font_family(first.clone());
            root.text_style().font_fallbacks = Some(rest.clone());
        }
        if let Some(weight) = self.weight {
            root = root.font_weight(weight);
        }
        if let Some(height) = height {
            root = root.line_height(height);
        }
        root
    }
}

#[derive(Clone)]
struct Style {
    #[cfg(feature = "gpui-offscreen-test")]
    mode: String,
    palette: ViewPalette,
    spacing: ViewSpacing,
    body: Option<Body>,
}
impl Style {
    fn new(t: &ResolvedTheme) -> Self {
        Self {
            #[cfg(feature = "gpui-offscreen-test")]
            mode: t.mode().to_owned(),
            palette: ViewPalette::from_theme(t),
            spacing: ViewSpacing::from_theme(t),
            body: Body::from_theme(t),
        }
    }
}

#[derive(Clone)]
pub(super) struct Follow {
    light: Style,
    dark: Style,
    current: Option<bool>,
}
impl RvfView {
    /// Called only for follow-mode mounts, synchronously before the first frame.
    pub(crate) fn follow_appearance(
        &mut self,
        themes: &AppearanceThemes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow = Some(Box::new(Follow {
            light: Style::new(&themes.light),
            dark: Style::new(&themes.dark),
            current: None,
        }));
        self.watch_appearance(window, cx);
    }

    /// Preserve the window's style across a coordinated remount. A fresh
    /// window takes its initial style from the source, not its subscriptions.
    pub(crate) fn inherit_dock_style(
        &mut self,
        previous: &gpui::Entity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = previous.read(cx);
        #[cfg(feature = "gpui-offscreen-test")]
        self.theme_mode.clone_from(&old.theme_mode);
        self.palette.clone_from(&old.palette);
        self.spacing = old.spacing;
        self.body.clone_from(&old.body);
        self.follow.clone_from(&old.follow);
        if self.follow.is_some() {
            self.watch_appearance(window, cx);
        }
    }

    fn watch_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_appearance(window.appearance());
        self.subscriptions
            .push(cx.observe_window_appearance(window, |this, w, cx| {
                if this.apply_appearance(w.appearance()) {
                    cx.notify();
                }
            }));
    }

    pub(super) fn apply_appearance(&mut self, appearance: WindowAppearance) -> bool {
        let Some(pair) = self.follow.as_mut() else {
            return false;
        };
        let next = dark(appearance);
        if pair.current == Some(next) {
            return false;
        }
        pair.current = Some(next);
        let style = if next { &pair.dark } else { &pair.light };
        let resolved = style.clone();
        self.apply_style(resolved);
        true
    }
    pub(crate) fn follows_appearance(&self) -> bool {
        self.follow.is_some()
    }
    pub(crate) fn apply_fixed_theme(&mut self, theme: &ResolvedTheme) {
        // Spacing and font metrics can invalidate a pending dock hit.
        self.tab_drag.invalidate();
        self.apply_style(Style::new(theme));
    }
    fn apply_style(&mut self, style: Style) {
        #[cfg(feature = "gpui-offscreen-test")]
        {
            self.theme_mode = Some(style.mode);
        }
        self.palette = style.palette;
        self.spacing = Some(style.spacing);
        self.body = style.body;
        self.prime_bounds_registry();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TextStyleRefinement, div};
    use ruviform_ui_theme::{ThemeResolver, TokenDocument};
    use serde_json::{Value, json};

    fn body(mut roles: Value) -> Body {
        roles["family"] = json!({"$type":"fontFamily","$value":["Opt-in", "Fallback"]});
        roles["weight"] = json!({"$type":"fontWeight","$value":700});
        let document = json!({
            "$extensions":{"dev.ruviform.dtcg-profile":{
                "profile":"rvf-dtcg-profile.v1","layer":"product","id":"body-layout","modes":["light"]
            }},
            "view":{"body":roles}
        });
        let document = TokenDocument::from_json(&document.to_string()).unwrap();
        let theme = ThemeResolver::resolve(&[document], "light").unwrap();
        Body::from_theme(&theme).unwrap()
    }

    fn apply(roles: Value, inherited: &TextStyle) -> TextStyleRefinement {
        body(roles)
            .apply_with(div(), inherited, px(16.0), 1.0)
            .text_style()
            .clone()
    }

    #[test]
    fn effective_body_geometry_rejects_partial_and_explicit_overflow_atomically() {
        let inherited = TextStyle {
            line_height: relative(1.3),
            ..TextStyle::default()
        };
        for roles in [
            json!({"lineHeight":{"$type":"number","$value":1e38}}),
            json!({"size":{"$type":"dimension","$value":{"value":3e38,"unit":"px"}}}),
            json!({
                "size":{"$type":"dimension","$value":{"value":3e38,"unit":"px"}},
                "lineHeight":{"$type":"number","$value":2}
            }),
        ] {
            let root = div().font_family("Original").font_weight(FontWeight(400.0));
            let original = div()
                .font_family("Original")
                .font_weight(FontWeight(400.0))
                .text_style()
                .clone();
            let actual = body(roles)
                .apply_with(root, &inherited, px(16.0), 1.0)
                .text_style()
                .clone();
            assert_eq!(actual, original, "never apply siblings on rejection");
        }
    }

    #[test]
    fn effective_body_geometry_preserves_valid_partial_and_absolute_inheritance() {
        let inherited = TextStyle {
            line_height: px(20.0).into(),
            ..TextStyle::default()
        };
        let size = json!({"$type":"dimension","$value":{"value":18,"unit":"px"}});
        let height = json!({"$type":"number","$value":1.5});
        for (roles, expected_size, expected_height) in [
            (json!({"size":size}), Some(px(18.0).into()), None),
            (json!({"lineHeight":height}), None, Some(relative(1.5))),
            (
                json!({"size":size, "lineHeight":height}),
                Some(px(18.0).into()),
                Some(relative(1.5)),
            ),
        ] {
            let style = apply(roles, &inherited);
            assert_eq!(style.font_family.as_deref(), Some("Opt-in"));
            assert_eq!(style.font_weight, Some(FontWeight(700.0)));
            assert!(style.font_fallbacks.is_some());
            assert_eq!(style.font_size, expected_size);
            assert_eq!(style.line_height, expected_height);
        }
    }

    #[test]
    fn effective_body_geometry_checks_device_underflow_and_local_root_style() {
        let inherited = TextStyle::default();
        let tiny_size = json!({"size":{"$type":"dimension","$value":{"value":1e-200,"unit":"px"}}});
        assert_eq!(apply(tiny_size, &inherited), TextStyleRefinement::default());

        // A nonzero f32 ratio can still resolve to zero with the current
        // element font size (which must take precedence over inherited size).
        let body = body(json!({"lineHeight":{"$type":"number","$value":1.5e-45}}));
        let original = div().text_size(px(0.25)).text_style().clone();
        let actual = body
            .apply_with(div().text_size(px(0.25)), &inherited, px(16.0), 1.0)
            .text_style()
            .clone();
        assert_eq!(actual, original);
    }
}
