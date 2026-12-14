//! Window-owned, pre-resolved visual state. Selection never remounts or
//! updates the caller's view model.
use super::{
    Context, ResolvedLength, ResolvedTheme, RvfView, SharedString, Styled, ViewPalette,
    ViewSpacing, Window, project_spacing, px,
};
use crate::AppearanceThemes;
use gpui::{Div, FontFallbacks, FontWeight, WindowAppearance, relative};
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

    pub(super) fn apply(&self, mut root: Div, scale: f64) -> Div {
        // Validate the entire projection before setting any field.
        if let Some(len) = self.size {
            let Some(size) = project_spacing(len, self.base, scale).filter(|v| *v > 0.0) else {
                return root;
            };
            if self.height.is_some_and(|h| !(size * h).is_finite()) {
                return root;
            }
            root = root.text_size(px(size));
        }
        if let Some((first, rest)) = &self.family {
            root = root.font_family(first.clone());
            root.text_style()
                .get_or_insert_with(Default::default)
                .font_fallbacks = Some(rest.clone());
        }
        if let Some(weight) = self.weight {
            root = root.font_weight(weight);
        }
        if let Some(height) = self.height {
            root = root.line_height(relative(height));
        }
        root
    }
}

#[derive(Clone)]
struct Style {
    palette: ViewPalette,
    spacing: ViewSpacing,
    body: Option<Body>,
}
impl Style {
    fn new(t: &ResolvedTheme) -> Self {
        Self {
            palette: ViewPalette::from_theme(t),
            spacing: ViewSpacing::from_theme(t),
            body: Body::from_theme(t),
        }
    }
}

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
        self.palette.clone_from(&style.palette);
        self.spacing = Some(style.spacing);
        self.body.clone_from(&style.body);
        self.prime_bounds_registry();
        true
    }
}
