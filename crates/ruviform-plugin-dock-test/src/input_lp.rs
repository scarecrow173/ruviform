//! Shared mouse-message `lParam` geometry and ordered-subsequence
//! helpers used by the B0 wire-pointer probe (`b0`) and the C2 `PoC`
//! pointer cases (`c2_poc::input`). Both lanes decode the same Win32
//! `MAKELPARAM` client-coordinate packing out of fixture journals, so
//! the math lives here exactly once.
//!
//! The word extraction in [`lp_xy`] is a deliberate truncating cast —
//! the low/high 16 bits are exactly what the packing means — and the
//! coordinate comparison in [`lp_near`] rounds f64 lane geometry into
//! device pixels, where truncation is the measurement.
#![expect(clippy::cast_possible_truncation)]

/// `MAKELPARAM` decode — signed client x in the low word, signed
/// client y in the high word.
pub(crate) fn lp_xy(lp: u32) -> (i32, i32) {
    fn word(bits: u32) -> i32 {
        i32::from((bits as u16).cast_signed())
    }
    (word(lp), word(lp >> 16))
}

/// `lParam` point within `tol` px of `expected` on both axes — the
/// wire→HWND coordinate round-trip's honest tolerance (rounding plus
/// any unmodeled non-client offset).
pub(crate) fn lp_near(lp: u32, expected: (f64, f64), tol: i32) -> bool {
    let (x, y) = lp_xy(lp);
    (x - expected.0.round() as i32).abs() <= tol && (y - expected.1.round() as i32).abs() <= tol
}

/// Ordered-subsequence check — every expected message name appears in
/// `msgs` in order; records the OS or plugin posts on its own are
/// tolerated between them. `name` extracts the message name from one
/// record so each lane keeps its own record type.
pub(crate) fn ordered_subsequence<T>(
    msgs: &[T],
    expected: &[&str],
    name: impl Fn(&T) -> &str,
) -> bool {
    let mut rest = msgs.iter();
    expected.iter().all(|want| rest.any(|m| name(m) == *want))
}
