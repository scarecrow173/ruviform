//! Non-RT, storage-independent tools for comparing immutable revisions.
//!
//! A consumer checks schema, lineage and resource budgets; this crate handles
//! ordered pairing and the conservative decision for one *already matched*
//! object changed on both branches. Neither operation applies a change.
//!
//! ```
//! use std::collections::BTreeMap;
//! use ruviform_vcs::{align, classify, Decision, Edits};
//!
//! let old = BTreeMap::from([(4, "one"), (8, "two")]);
//! let new = BTreeMap::from([(4, "three")]);
//! let removed: Vec<_> = align(&old, &new)
//!     .filter_map(|(id, _, after)| after.is_none().then_some(*id))
//!     .collect();
//! assert_eq!(removed, [8]);
//! let ours = Edits::modified([["layout.x", "layout.y"]]);
//! let theirs = Edits::modified([["layout"]]);
//! assert_eq!(classify(&ours, &theirs), Decision::OverlappingFields);
//! ```

#![forbid(unsafe_code)]

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

mod git_tree;
pub use git_tree::{
    GitTreeDecodeError, GitTreeEntry, GitTreeLimits, GitTreeMode, GitTreeRecordError,
    decode_ls_tree_zl,
};

/// Walks the union in ascending key order, with no cloning or temporary set.
///
/// The tuple contains a borrowed key, then the before and after values. At
/// least one value is present. Equal keys use the key from `before`; equal
/// values are **not** suppressed. The caller can check cancellation per row.
pub fn align<'a, K: Ord, V>(
    before: &'a BTreeMap<K, V>,
    after: &'a BTreeMap<K, V>,
) -> impl Iterator<Item = (&'a K, Option<&'a V>, Option<&'a V>)> {
    let mut left = before.iter().peekable();
    let mut right = after.iter().peekable();
    std::iter::from_fn(move || {
        let order = match (left.peek(), right.peek()) {
            (Some((a, _)), Some((b, _))) => a.cmp(b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => return None,
        };
        match order {
            Ordering::Less => left.next().map(|(k, v)| (k, Some(v), None)),
            Ordering::Greater => right.next().map(|(k, v)| (k, None, Some(v))),
            Ordering::Equal => {
                let (k, a) = left.next()?;
                let (_, b) = right.next()?;
                Some((k, Some(a), Some(b)))
            }
        }
    })
}

/// One descendant's changes to a single identity, relative to a common base.
pub struct Edits<'a>(Action<'a>);

enum Action<'a> {
    Add,
    Remove,
    Modify(BTreeSet<&'a str>),
    Unknown,
}

impl<'a> Edits<'a> {
    /// A new identity, without proof of shared creation.
    pub const ADDED: Self = Self(Action::Add);
    /// Removal of a base object.
    pub const REMOVED: Self = Self(Action::Remove);

    /// Each row supplies the canonical, dot-separated field paths of one
    /// change. A digest-only row, empty input, or empty path component makes
    /// the evidence incomplete. Raw field values are not required.
    #[must_use]
    pub fn modified(rows: impl IntoIterator<Item = impl IntoIterator<Item = &'a str>>) -> Self {
        let mut paths = BTreeSet::new();
        for row in rows {
            let mut present = false;
            for path in row {
                if path.split('.').any(str::is_empty) {
                    return Self(Action::Unknown);
                }
                paths.insert(path);
                present = true;
            }
            if !present {
                return Self(Action::Unknown);
            }
        }
        if paths.is_empty() {
            Self(Action::Unknown)
        } else {
            Self(Action::Modify(paths))
        }
    }
}

/// A conflict decision, not an apply receipt. Unrecognized decisions must
/// block automatic composition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
    /// Two independent changes to separate fields.
    Disjoint,
    /// Both descendants removed the object; emit one deletion.
    SameDeletion,
    /// An addition competes for the same identity.
    AmbiguousIdentity,
    /// One side deleted an object the other changed.
    DeleteVsModify,
    /// At least one field or a containing subtree changed on both sides.
    OverlappingFields,
    /// Evidence is insufficient for a field-level decision.
    Unknown,
}

/// Classifies the changes to one object that both descendants touched.
///
/// An addition takes precedence over any other evidence. No automatic
/// resolution is inferred just because competing values have equal hashes.
#[must_use]
pub fn classify(ours: &Edits<'_>, theirs: &Edits<'_>) -> Decision {
    fn covered(fields: &BTreeSet<&str>, path: &str) -> bool {
        fields.contains(path)
            || path
                .match_indices('.')
                .any(|(end, _)| fields.contains(&path[..end]))
    }
    match (&ours.0, &theirs.0) {
        (Action::Add, _) | (_, Action::Add) => Decision::AmbiguousIdentity,
        (Action::Remove, Action::Remove) => Decision::SameDeletion,
        (Action::Remove, _) | (_, Action::Remove) => Decision::DeleteVsModify,
        (Action::Unknown, _) | (_, Action::Unknown) => Decision::Unknown,
        (Action::Modify(a), Action::Modify(b)) => {
            if a.iter().any(|path| covered(b, path)) || b.iter().any(|path| covered(a, path)) {
                Decision::OverlappingFields
            } else {
                Decision::Disjoint
            }
        }
    }
}

/// Width of a full provider object ID, **not** a content hash or proof of
/// object existence. No algorithm or provider is invoked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ObjectFormat {
    /// SHA-1 (40 hex digits).
    Sha1,
    /// SHA-256 (64 hex digits).
    Sha256,
}

impl ObjectFormat {
    /// Full object ID length in ASCII bytes.
    #[must_use]
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }

    /// Shape only: both hex cases and an all-zero sentinel are permitted.
    #[must_use]
    pub fn is_hex(self, id: &str) -> bool {
        id.len() == self.hex_len() && id.bytes().all(|b| b.is_ascii_hexdigit())
    }

    /// Lowercase wire spelling. Like [`Self::is_hex`], this tests shape only.
    #[must_use]
    pub fn is_canonical(self, id: &str) -> bool {
        self.is_hex(id) && !id.bytes().any(|b| b.is_ascii_uppercase())
    }

    /// Full hex in either case, with the all-zero sentinel rejected.
    #[must_use]
    pub fn is_nonzero(self, id: &str) -> bool {
        self.is_hex(id) && id.bytes().any(|b| b != b'0')
    }
}
