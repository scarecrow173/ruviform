//! Consumer checks for ordered comparison, edits and revision spelling.
use std::collections::{BTreeMap, BTreeSet};

use ruviform_vcs::{Decision, Edits, ObjectFormat, align, classify};

#[test]
fn sorted_pairing_matches_an_independent_union_oracle() {
    fn data(mask: u8, offset: u8) -> BTreeMap<u8, u8> {
        (0..6)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| (i, i + offset))
            .collect()
    }
    for left in 0..64 {
        let before = data(left, 0);
        for right in 0..64 {
            let after = data(right, 1);
            let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
            let expected = keys.into_iter().map(|k| (k, before.get(k), after.get(k)));
            assert!(align(&before, &after).eq(expected), "masks {left}, {right}");
        }
    }
}

#[test]
fn borrows_non_clone_values_and_keeps_unchanged_rows() {
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    struct Key(u8);
    struct Value(u8);
    let map = BTreeMap::from([(Key(42), Value(1)), (Key(99), Value(2))]);
    let mut rows = align(&map, &map);
    let (key, Some(a), Some(b)) = rows.next().unwrap() else {
        panic!("both values required")
    };
    assert_eq!(key, &Key(42));
    assert!(std::ptr::eq(a, b));
    assert_eq!(a.0, 1);
    assert_eq!(rows.next().unwrap().0, &Key(99));
    assert!(rows.next().is_none());
}

fn assert_pair(left: &Edits<'_>, right: &Edits<'_>, expected: Decision) {
    assert_eq!(classify(left, right), expected);
    assert_eq!(classify(right, left), expected);
}

#[test]
fn additions_never_assume_common_lineage_and_removals_collapse_only_in_pairs() {
    let edit = Edits::modified([["name"]]);
    let unknown = Edits::modified([[]]);
    for other in [&Edits::ADDED, &Edits::REMOVED, &edit, &unknown] {
        assert_pair(&Edits::ADDED, other, Decision::AmbiguousIdentity);
    }
    for other in [&edit, &unknown] {
        assert_pair(&Edits::REMOVED, other, Decision::DeleteVsModify);
    }
    assert_pair(&Edits::REMOVED, &Edits::REMOVED, Decision::SameDeletion);
}

#[test]
fn field_overlap_is_segment_based_and_independent_of_row_order() {
    let a = Edits::modified([
        ["picture.title", "picture.title"],
        ["fader.value", "音.位置"],
    ]);
    for path in [
        "picture",
        "picture.title",
        "picture.title.en",
        "fader.value.x",
        "音",
        "音.位置",
    ] {
        assert_pair(&a, &Edits::modified([[path]]), Decision::OverlappingFields);
    }
    for path in ["picture.title2", "pictures", "fader.pan", "音.配置", "音色"] {
        assert_pair(&a, &Edits::modified([[path]]), Decision::Disjoint);
    }
}

#[test]
fn uncertain_row_blocks_composition_even_with_known_evidence() {
    let edit = Edits::modified([["title"]]);
    let none: [[&str; 1]; 0] = [];
    assert_pair(&edit, &Edits::modified(none), Decision::Unknown);
    assert_pair(
        &edit,
        &Edits::modified([vec!["title"], vec![]]),
        Decision::Unknown,
    );
    for path in ["", "a.", "a..b", ".b"] {
        assert_pair(&edit, &Edits::modified([[path]]), Decision::Unknown);
    }
}

#[test]
fn formats_separate_canonical_spelling_from_write_sentinels() {
    for (format, n) in [(ObjectFormat::Sha1, 40), (ObjectFormat::Sha256, 64)] {
        assert_eq!(format.hex_len(), n);
        let ordinary = "1a".repeat(n / 2);
        assert!(format.is_canonical(&ordinary));
        assert!(format.is_nonzero(&ordinary));
        let upper = ordinary.to_uppercase();
        assert!(format.is_hex(&upper));
        assert!(format.is_nonzero(&upper));
        assert!(!format.is_canonical(&upper));
        let sentinel = "0".repeat(n);
        assert!(format.is_canonical(&sentinel));
        assert!(!format.is_nonzero(&sentinel));
        for bad in [
            "a".repeat(n - 1),
            "a".repeat(n + 1),
            "g".repeat(n),
            "é".repeat(n / 2),
            " ".repeat(n),
        ] {
            assert!(!format.is_hex(&bad));
            assert!(!format.is_canonical(&bad));
            assert!(!format.is_nonzero(&bad));
        }
    }
}
