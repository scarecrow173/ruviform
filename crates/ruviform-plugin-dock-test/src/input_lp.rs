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

/// Numeric mouse/input message id to its journal name — the shared
/// decode both the B0 wire probe and the drag classifier use when
/// reading the CLAP fixture's integer-message journal dialect.
pub(crate) fn mouse_message_name(msg: u32) -> Option<&'static str> {
    Some(match msg {
        0x0200 => "WM_MOUSEMOVE",
        0x0201 => "WM_LBUTTONDOWN",
        0x0202 => "WM_LBUTTONUP",
        0x0203 => "WM_LBUTTONDBLCLK",
        0x0204 => "WM_RBUTTONDOWN",
        0x0205 => "WM_RBUTTONUP",
        0x0206 => "WM_RBUTTONDBLCLK",
        0x0207 => "WM_MBUTTONDOWN",
        0x0208 => "WM_MBUTTONUP",
        0x0209 => "WM_MBUTTONDBLCLK",
        0x020A => "WM_MOUSEWHEEL",
        0x020E => "WM_MOUSEHWHEEL",
        0x0215 => "WM_CAPTURECHANGED",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp_xy_decodes_signed_makelparam() {
        // Positive quadrant, negative x (sign bit in the low word),
        // and negative y (sign bit in the high word).
        assert_eq!(lp_xy(0x0000_0000), (0, 0));
        assert_eq!(lp_xy(0x0064_0032), (50, 100));
        assert_eq!(lp_xy(0x0000_FFFF), (-1, 0));
        assert_eq!(lp_xy(0xFFFF_0000), (0, -1));
        assert_eq!(lp_xy(0xFFF9_0007), (7, -7));
    }

    #[test]
    fn lp_near_compares_within_tolerance() {
        assert!(lp_near(0x0064_0032, (50.0, 100.0), 5));
        assert!(lp_near(0x0064_0032, (54.0, 96.0), 5));
        assert!(!lp_near(0x0064_0032, (56.0, 100.0), 5));
        assert!(!lp_near(0x0064_0032, (50.0, 94.0), 5));
    }

    #[test]
    fn ordered_subsequence_allows_noise_between() {
        let msgs = ["a", "noise", "b", "c"];
        assert!(ordered_subsequence(&msgs, &["a", "b", "c"], |m| m));
        assert!(ordered_subsequence(&msgs, &["a", "c"], |m| m));
        assert!(!ordered_subsequence(&msgs, &["b", "a"], |m| m));
        assert!(!ordered_subsequence(&msgs, &["a", "d"], |m| m));
    }

    #[test]
    fn mouse_message_name_decodes_the_journal_set() {
        assert_eq!(mouse_message_name(0x0200), Some("WM_MOUSEMOVE"));
        assert_eq!(mouse_message_name(0x0202), Some("WM_LBUTTONUP"));
        assert_eq!(mouse_message_name(0x0215), Some("WM_CAPTURECHANGED"));
        assert_eq!(mouse_message_name(0x9999), None);
    }
}
