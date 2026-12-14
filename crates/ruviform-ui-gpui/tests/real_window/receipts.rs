//! Test-only observations. No desktop or OS input is synthesized here.
type Receipt = (&'static str, String);

#[derive(Default)]
pub(super) struct TextAreaLegs {
    pub dpi: Option<Receipt>,
    pub ime: Option<Receipt>,
    pub pixels: Option<Receipt>,
}

impl TextAreaLegs {
    pub(super) fn complete(self, reason: &str) -> [(&'static str, &'static str, String); 3] {
        [
            ("multi-dpi", self.dpi),
            ("ime", self.ime),
            ("pixels", self.pixels),
        ]
        .map(|(leg, observation)| {
            let (status, note) =
                observation.unwrap_or_else(|| ("not_run", format!("not reached: {reason}")));
            (leg, status, note)
        })
    }
}

/// Tab / Down / Enter / Tab / Space / Enter. Totals alone cannot
/// distinguish two Space activations from one of each button key.
pub(super) fn keyboard_counts_match(counts: [usize; 6]) -> bool {
    counts == [0, 0, 1, 0, 1, 1]
}

#[test]
fn early_exit_records_unreached_legs_without_overwriting_measured_ones() {
    let empty = TextAreaLegs::default().complete("no desktop");
    assert_eq!(
        empty.each_ref().map(|row| row.0),
        ["multi-dpi", "ime", "pixels"]
    );
    assert!(
        empty
            .iter()
            .all(|(_, status, note)| *status == "not_run" && note.contains("no desktop"))
    );
    let partial = TextAreaLegs {
        dpi: Some(("pass", "two measured scales".into())),
        ime: Some(("not_run", "IME unavailable".into())),
        pixels: None,
    }
    .complete("foreground lost");
    assert_eq!(partial[0].1, "pass");
    assert_eq!(partial[1].2, "IME unavailable");
    assert_eq!(
        partial[2],
        ("pixels", "not_run", "not reached: foreground lost".into())
    );
}

#[test]
fn identical_totals_do_not_prove_keyboard_routing() {
    assert!(keyboard_counts_match([0, 0, 1, 0, 1, 1]));
    for wrong in [[0, 1, 0, 0, 1, 1], [0, 0, 1, 1, 0, 1], [0, 0, 1, 0, 2, 0]] {
        assert!(!keyboard_counts_match(wrong));
    }
}
