//! Opt-in canonical body typography. Product vocabulary is never guessed.
use crate::{ResolvedLength, ResolvedTheme, ResolvedValue};
const FAMILY: &str = "view.body.family";
const WEIGHT: &str = "view.body.weight";
const SIZE: &str = "view.body.size";
const LINE: &str = "view.body.lineHeight";

/// A malformed body style is rejected atomically.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyStyleError {
    /// Wrong DTCG type for this role.
    WrongType(&'static str),
    /// An empty family name or out-of-domain numeric value.
    InvalidValue(&'static str),
}
impl BodyStyleError {
    /// Canonical role, never the supplied value.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::WrongType(k) | Self::InvalidValue(k) => k,
        }
    }
}
impl std::fmt::Display for BodyStyleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self {
            Self::WrongType(_) => "wrong token type",
            Self::InvalidValue(_) => "invalid value",
        };
        write!(f, "{}: {reason}", self.key())
    }
}
impl std::error::Error for BodyStyleError {}

/// Optional fields inherit from the backend. No font is loaded or selected here.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyStyle {
    family: Option<Vec<String>>,
    weight: Option<u16>,
    size: Option<ResolvedLength>,
    line_height: Option<f64>,
}
impl BodyStyle {
    /// Resolve only explicit canonical roles; no declarations means no override.
    ///
    /// # Errors
    /// Any invalid declaration rejects the entire style, including valid siblings.
    pub fn from_theme(theme: &ResolvedTheme) -> Result<Option<Self>, BodyStyleError> {
        use BodyStyleError::{InvalidValue, WrongType};
        use ResolvedValue as V;
        let family = match theme.get(FAMILY) {
            None => None,
            Some(V::FontFamily(names)) => {
                if names.is_empty() || names.iter().any(|name| name.trim().is_empty()) {
                    return Err(InvalidValue(FAMILY));
                }
                Some(names.clone())
            }
            Some(_) => return Err(WrongType(FAMILY)),
        };
        let weight = match theme.get(WEIGHT) {
            None => None,
            Some(V::FontWeight(n)) if (1..=1000).contains(n) => Some(*n),
            Some(V::FontWeight(_)) => return Err(InvalidValue(WEIGHT)),
            Some(_) => return Err(WrongType(WEIGHT)),
        };
        let size = match theme.get(SIZE) {
            None => None,
            Some(V::Length(len)) if len.value.is_finite() && len.value > 0.0 => Some(*len),
            Some(V::Length(_)) => return Err(InvalidValue(SIZE)),
            Some(_) => return Err(WrongType(SIZE)),
        };
        let line_height = match theme.get(LINE) {
            None => None,
            Some(V::Number(n)) if n.is_finite() && *n > 0.0 => Some(*n),
            Some(V::Number(_)) => return Err(InvalidValue(LINE)),
            Some(_) => return Err(WrongType(LINE)),
        };
        if family.is_none() && weight.is_none() && size.is_none() && line_height.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            family,
            weight,
            size,
            line_height,
        }))
    }
    /// Ordered primary and fallback family names.
    #[must_use]
    pub fn family(&self) -> Option<&[String]> {
        self.family.as_deref()
    }
    /// Resolved numeric font weight.
    #[must_use]
    pub const fn weight(&self) -> Option<u16> {
        self.weight
    }
    /// Positive size with original unit and snapping hint.
    #[must_use]
    pub const fn size(&self) -> Option<ResolvedLength> {
        self.size
    }
    /// Multiplier relative to the effective font size.
    #[must_use]
    pub const fn line_height(&self) -> Option<f64> {
        self.line_height
    }
}
