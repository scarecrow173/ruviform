//! Optional input audit for the RF v1 profile, not a DTCG 2025.10
//! conformance checker. Run on the original text before Value can collapse
//! duplicate members. Findings never contain token values.
use crate::TokenError;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::collections::BTreeSet;
use std::fmt;

/// Declaration order is diagnostic name order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum FindingKind {
    /// A decoded object key was repeated.
    DuplicateMember,
    /// A token also declares child objects.
    MixedTokenGroup,
    /// A path segment contains a dot or a brace.
    NonPortableName,
    /// The document root is not a token.
    RootValue,
    /// This construct is outside the RF v1 profile.
    UnsupportedInV1,
}

/// A source location relative to the containing document.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProfileFinding {
    /// RFC 6901 pointer to the offending member.
    pub pointer: String,
    /// One category per pointer and condition.
    pub kind: FindingKind,
    /// Decoded member name.
    pub key: String,
}

/// Inspect shape and duplicate keys, not token types, aliases or values.
/// The ordinary parser and resolver remain authoritative after this pass.
///
/// # Errors
/// Malformed input returns the existing parser location and error kind.
pub fn inspect_document_json(text: &str) -> Result<Vec<ProfileFinding>, TokenError> {
    let mut findings = BTreeSet::new();
    let mut de = serde_json::Deserializer::from_str(text);
    Scan {
        path: String::new(),
        tokens: true,
        out: &mut findings,
    }
    .deserialize(&mut de)
    .and_then(|_| de.end())
    .map_err(|e| TokenError::MalformedJson {
        line: e.line(),
        column: e.column(),
        message: e.to_string(),
    })?;
    Ok(findings.into_iter().collect())
}

struct Scan<'a> {
    path: String,
    tokens: bool,
    out: &'a mut BTreeSet<ProfileFinding>,
}

impl<'de> DeserializeSeed<'de> for Scan<'_> {
    type Value = bool;
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<bool, D::Error> {
        de.deserialize_any(self)
    }
}

impl Scan<'_> {
    fn report(&mut self, pointer: &str, key: &str, kind: FindingKind) {
        self.out.insert(ProfileFinding {
            pointer: pointer.to_owned(),
            kind,
            key: key.to_owned(),
        });
    }
}

impl<'de> Visitor<'de> for Scan<'_> {
    // A parent only needs to know whether the child was an object.
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E>(self, _: bool) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_i64<E>(self, _: i64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_u64<E>(self, _: u64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_f64<E>(self, _: f64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_str<E>(self, _: &str) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_unit<E>(self) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        let mut i = 0usize;
        while seq
            .next_element_seed(Scan {
                path: format!("{}/{i}", self.path),
                tokens: false,
                out: self.out,
            })?
            .is_some()
        {
            i += 1;
        }
        Ok(false)
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<bool, A::Error> {
        use FindingKind as K;
        let mut keys = BTreeSet::new();
        let mut children = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            let path = format!(
                "{}/{}",
                self.path,
                key.replace('~', "~0").replace('/', "~1")
            );
            if !keys.insert(key.clone()) {
                self.report(&path, &key, K::DuplicateMember);
            }
            let child = self.tokens && !key.starts_with('$');
            if self.tokens {
                match key.as_str() {
                    "$value" if self.path.is_empty() => self.report(&path, &key, K::RootValue),
                    "$ref" | "$root" | "$extends" => self.report(&path, &key, K::UnsupportedInV1),
                    _ if child && key.contains(['.', '{', '}']) => {
                        self.report(&path, &key, K::NonPortableName);
                    }
                    _ => {}
                }
            }
            let object = map.next_value_seed(Scan {
                path: path.clone(),
                tokens: child,
                out: self.out,
            })?;
            if child && object {
                children.push((path, key));
            }
        }
        if !self.path.is_empty() && keys.contains("$value") {
            for (path, key) in children {
                self.report(&path, &key, K::MixedTokenGroup);
            }
        }
        Ok(true)
    }
}
