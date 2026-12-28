//! Win32 rectangles in physical screen coordinates; GPUI bounds in the
//! selected display's logical coordinate space. No process or window state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Layout {
    pub(super) origin: [i32; 2],
    pub(super) size: [u32; 2],
    pub(super) dpi: u32,
}

impl Layout {
    pub(super) fn checked(
        full: [i32; 4],
        work: [i32; 4],
        // x, y, width, height from the pinned display itself.
        bounds: [f64; 4],
        visible: [f64; 4],
    ) -> Option<Self> {
        // With a top/left inset, WINDOWPLACEMENT uses workspace coordinates,
        // not the screen coordinates of the captured release. Don't guess.
        if full[..2] != work[..2] || bounds[..2] != visible[..2] {
            return None;
        }
        let span = |r: [i32; 4], i| u32::try_from(i64::from(r[i + 2]) - i64::from(r[i])).ok();
        let size = [span(work, 0)?, span(work, 1)?];
        let full_size = [span(full, 0)?, span(full, 1)?];
        let dpi = (96. * f64::from(full_size[0]) / bounds[2]).round();
        if !(1.0..=f64::from(u32::MAX)).contains(&dpi) {
            return None;
        }
        let matches =
            |logical: f64, physical: f64| (logical * (dpi / 96.) - physical).abs() <= 0.25;
        let mut origin = [0; 2];
        for i in 0..2 {
            if size[i] == 0
                || size[i] > full_size[i]
                || !matches(bounds[i + 2], f64::from(full_size[i]))
                || !matches(visible[i + 2], f64::from(size[i]))
                || !matches(visible[i], f64::from(work[i]))
                || visible[i].fract() != 0.
                || !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&visible[i])
            {
                return None;
            }
            // WindowSpec carries integer logical positions. Use the origin
            // supplied by GPUI, not a global desktop coordinate conversion.
            #[expect(clippy::cast_possible_truncation)]
            {
                origin[i] = visible[i] as i32;
            }
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let dpi = dpi as u32;
        Some(Self { origin, size, dpi })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Screen {
    pub(super) id: u64,
    pub(super) uuid: u128,
    pub(super) full: [i32; 4],
    pub(super) work: [i32; 4],
    pub(super) layout: Option<Layout>,
}

// Keep the index stable across arbitrary enumeration order. Reject ambiguity
// even if one of the colliding displays has no representable logical origin.
pub(super) fn supported(mut screens: Vec<Screen>) -> Vec<Screen> {
    screens.sort_unstable_by_key(|s| s.id);
    for (i, a) in screens.iter().enumerate() {
        if a.full[0] >= a.full[2]
            || a.full[1] >= a.full[3]
            || screens[..i].iter().any(|b| {
                a.id == b.id
                    || a.uuid == b.uuid
                    || (a.full[0] < b.full[2]
                        && b.full[0] < a.full[2]
                        && a.full[1] < b.full[3]
                        && b.full[1] < a.full[3])
            })
        {
            return vec![];
        }
    }
    screens.retain(|s| s.layout.is_some());
    screens
}

// A reservation belongs to the complete, ordered set that supplied its
// work-area index. Recheck at both open and publish, never remap by position.
pub(super) fn selected(reserved: &[Screen], index: usize, current: &[Screen]) -> Option<u64> {
    if reserved != current {
        return None;
    }
    reserved.get(index).map(|screen| screen.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn left() -> Screen {
        let full = [-1920, 0, 0, 1080];
        let work = [-1920, 0, 0, 1020];
        Screen {
            id: 8,
            uuid: 42,
            full,
            work,
            layout: Layout::checked(
                full,
                work,
                [-1280., 0., 1280., 720.],
                [-1280., 0., 1280., 680.],
            ),
        }
    }

    #[test]
    fn negative_origin_uses_selected_visible_bounds_and_dpi() {
        let s = left();
        assert_eq!(
            s.layout,
            Some(Layout {
                origin: [-1280, 0],
                size: [1920, 1020],
                dpi: 144
            })
        );
        let bounds = [-1280., 0., 1280., 720.];
        for bad in [
            [-1920., 0., 1280., 680.],
            [-1280., 0., 1280., 681.],
            [-1280., 0., f64::NAN, 680.],
        ] {
            assert!(Layout::checked(s.full, s.work, bounds, bad).is_none());
        }
        assert!(Layout::checked(s.full, [-1920, 30, 0, 1080], bounds, bounds).is_none());
        assert!(
            Layout::checked(
                [-1919, 0, 1, 1080],
                [-1919, 0, 1, 1080],
                [-1919. / 1.5, 0., 1280., 720.],
                [-1919. / 1.5, 0., 1280., 720.]
            )
            .is_none()
        );
    }

    #[test]
    fn selection_is_order_independent_but_not_fungible_after_monitor_changes() {
        let left = left();
        let full = [0, 0, 1920, 1080];
        let bounds = [0., 0., 1920., 1080.];
        let primary = Screen {
            id: 3,
            uuid: 6,
            full,
            work: full,
            layout: Layout::checked(full, full, bounds, bounds),
        };
        let chosen = supported(vec![left.clone(), primary.clone()]);
        assert_eq!(chosen, [primary.clone(), left.clone()]);
        assert_eq!(chosen, supported(vec![primary.clone(), left.clone()]));
        assert_eq!(selected(&chosen, 1, &chosen), Some(left.id));
        assert_eq!(selected(&chosen, 2, &chosen), None);
        assert_eq!(
            selected(&chosen, 1, &supported(vec![primary.clone()])),
            None
        );
        let mut changed = left.clone();
        changed.work[3] -= 3;
        changed.layout = Layout::checked(
            changed.full,
            changed.work,
            [-1280., 0., 1280., 720.],
            [-1280., 0., 1280., 678.],
        );
        assert_eq!(
            selected(&chosen, 1, &supported(vec![primary.clone(), changed])),
            None
        );
        for mut ambiguous in [primary.clone(), left.clone()] {
            ambiguous.layout = None;
            assert_eq!(
                supported(vec![primary.clone(), left.clone(), ambiguous]),
                []
            );
        }
        let mut overlap = left;
        overlap.full[2] = 1;
        assert_eq!(supported(vec![primary, overlap]), []);
    }
}

// open_window_with_client_size positions the visible frame and sizes the
// client independently. The whole visible frame must fit. Allow one
// physical pixel of DPI rounding per requested edge, never for overflow.
pub(super) fn measured_axis(
    frame: [i32; 2],
    client: [i32; 2],
    (origin, length): (i32, u32),
    work: [i32; 2],
    dpi: u32,
) -> bool {
    let span = i64::from(client[1]) - i64::from(client[0]);
    let left = i64::from(frame[0]);
    if dpi == 0 || length == 0 || span <= 0 || i64::from(frame[1]) - left < span {
        return false;
    }
    let right = left + span;
    let within_pixel = |actual: i64, logical: i128| {
        (i128::from(actual) * 96).abs_diff(logical * i128::from(dpi)) <= 96
    };
    left >= i64::from(work[0])
        && frame[1] <= work[1]
        && within_pixel(span, i128::from(length))
        && within_pixel(left, i128::from(origin))
        && within_pixel(right, i128::from(origin) + i128::from(length))
}

#[cfg(test)]
mod placement_tests {
    use super::measured_axis;

    #[test]
    fn visible_frame_origin_and_client_size_are_independent() {
        // Windows, 96 DPI. An ordinary title bar adds 32 visible pixels
        // vertically. Centering the client inside the frame shifts the drop.
        let fits = |frame, height| measured_axis(frame, [0, height], (396, 320), [0, 1032], 96);
        assert!(fits([396, 748], 320));
        assert!(!fits([380, 732], 320));
        assert!(!fits([396, 748], 318));
    }

    #[test]
    fn measured_primary_dock_accepts_decoration_not_default_or_clipped_placement() {
        // At 150%: logical 20..100 => physical 30..150. Odd frame = 15px.
        let fits = |frame, work_end| measured_axis(frame, [0, 120], (20, 80), [0, work_end], 144);
        assert!(fits([30, 165], 165));
        assert!(fits([29, 164], 164)); // one pixel of quantization
        assert!(!fits([32, 167], 200));
        assert!(!fits([30, 165], 164)); // client fits but the frame would be clipped
        assert!(!fits([30, 165], 149)); // work area shrank
        assert!(!fits([40, 100], 200)); // impossible negative frame size
        assert!(!measured_axis([30, 165], [0, 120], (20, 80), [0, 200], 96));
        assert!(!measured_axis(
            [0, 1],
            [0, 1],
            (i32::MAX, u32::MAX),
            [0, i32::MAX],
            u32::MAX
        ));
    }
}

#[cfg(test)]
#[test]
fn negative_work_origin_accepts_measured_edges_not_a_primary_fallback() {
    let fits = |frame| measured_axis(frame, [0, 720], (-1280, 480), [-1920, 0], 144);
    assert!(fits([-1920, -1185])); // 15px decoration, logical left -1280 at 150%
    assert!(!fits([-1921, -1186])); // frame origin is outside rcWork
    assert!(!fits([0, 735])); // defaulted to primary
}
