//! Canonical view-role audit. A bound token has the expected type;
//! unit conversion and rendering belong to the driver.
use crate::{ResolvedTheme, ResolvedValue};

/// Value required by a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RoleKind {
    /// A resolved sRGB color.
    Color,
    /// A dimension in px or rem.
    Length,
}

macro_rules! roles {
    ($($name:ident : $key:literal => $kind:ident),+ $(,)?) => {
        /// One field in the backend-independent view style.
        #[non_exhaustive]
        #[derive(Debug,Clone,Copy,PartialEq,Eq)]
        pub enum ViewRole { $(#[doc=concat!("`",$key,"`")] $name),+ }
        /// Stable report order, independent of the document's key order.
        pub const VIEW_ROLES_V1:[ViewRole;17] = [$(ViewRole::$name),+];
        impl ViewRole {
            /// Canonical DTCG path.
            #[must_use]
            pub const fn key(self) -> &'static str {match self {$(Self::$name => $key),+}}
            /// Type expected by the renderer.
            #[must_use]
            pub const fn expected(self)->RoleKind {match self {$(Self::$name=>RoleKind::$kind),+}}
        }
    };
}
roles! {
    SurfaceBg: "surface.bg" => Color,
    SurfaceRaised: "surface.raised" => Color,
    SurfaceBorder: "surface.border" => Color,
    TextPrimary: "text.primary" => Color,
    TextDim: "text.dim" => Color,
    AccentPrimary: "accent.primary" => Color,
    StateError: "state.error" => Color,
    StateDisabled: "state.disabled" => Color,
    ControlTrack: "control.track" => Color,
    ControlFill: "control.fill" => Color,
    ControlThumb: "control.thumb" => Color,
    VizWaveform: "viz.waveform" => Color,
    VizWaveformRms: "viz.waveform_rms" => Color,
    VizBaseline: "viz.baseline" => Color,
    VizCursor: "viz.cursor" => Color,
    SpaceSm: "space.sm" => Length,
    SpaceMd: "space.md" => Length,
}

/// A missing role and a present but incompatible value are distinct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RoleStatus {
    /// Present and type-compatible.
    Bound,
    /// Canonical path not supplied.
    Missing,
    /// Present but not usable for this field.
    WrongType {
        /// The token's DTCG type.
        actual: &'static str,
    },
}

/// One result in canonical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleInspection {
    /// Field inspected.
    pub role: ViewRole,
    /// Resolution status.
    pub status: RoleStatus,
}

/// Complete inspection, including missing roles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewThemeReport {
    /// All v1 roles in canonical order.
    pub rows: [RoleInspection; 17],
}
impl ViewThemeReport {
    /// True only when all required paths have the expected value types.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.rows.iter().all(|r| r.status == RoleStatus::Bound)
    }
}

/// Inspect without changing fallback behavior. Strict clients can reject
/// partial themes before creating a view:
/// ```
/// use ruviform_ui_theme::{generated::synvelis_dark, view_roles::inspect_view_theme};
/// let theme = synvelis_dark::Theme::new();
/// assert!(inspect_view_theme(theme.resolved_theme()).is_complete());
/// ```
#[must_use]
pub fn inspect_view_theme(theme: &ResolvedTheme) -> ViewThemeReport {
    use ResolvedValue as V;
    ViewThemeReport {
        rows: VIEW_ROLES_V1.map(|role| RoleInspection {
            role,
            status: match (role.expected(), theme.get(role.key())) {
                (_, None) => RoleStatus::Missing,
                (RoleKind::Color, Some(V::Color(_))) | (RoleKind::Length, Some(V::Length(_))) => {
                    RoleStatus::Bound
                }
                (_, Some(value)) => RoleStatus::WrongType {
                    actual: match value {
                        V::Color(_) => "color",
                        V::Length(_) => "dimension",
                        V::FontFamily(_) => "fontFamily",
                        V::FontWeight(_) => "fontWeight",
                        V::Number(_) => "number",
                        V::Duration(_) => "duration",
                        V::CubicBezier(_) => "cubicBezier",
                        V::StrokeStyle(_) => "strokeStyle",
                    },
                },
            },
        }),
    }
}
