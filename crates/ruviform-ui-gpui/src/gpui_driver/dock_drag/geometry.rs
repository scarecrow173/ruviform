//! Client origins and desktop work areas are physical. A monitor's
//! logical origin is independent of its local scale.
use super::{DockDesktop, DockWorkArea, OsWindowGeometry};
use ruviform_ui::{LogicalPosition, LogicalSize, WindowId, WindowSpec};

pub(super) enum Location {
    Client(WindowId, [f64; 2]),
    Outside { area: usize, spec: WindowSpec },
}

impl OsWindowGeometry {
    pub(super) fn usable(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.scale_factor.is_finite()
            && self.scale_factor > 0.
            && (f64::from(self.width.max(self.height)) / self.scale_factor).is_finite()
    }

    fn local(self, [x, y]: [f64; 2]) -> Option<[f64; 2]> {
        let (x, y) = (x - f64::from(self.origin_x), y - f64::from(self.origin_y));
        if (0.0..f64::from(self.width)).contains(&x) && (0.0..f64::from(self.height)).contains(&y) {
            Some([x / self.scale_factor, y / self.scale_factor])
        } else {
            None
        }
    }
}

impl DockWorkArea {
    fn place(&self, at: [f64; 2], mut spec: WindowSpec) -> Option<WindowSpec> {
        let g = self.physical;
        let fit = |start: i32, requested: u32, span: u32, offset: f64| {
            let available = (f64::from(span) / g.scale_factor).floor();
            if requested == 0 || !(1.0..=f64::from(u32::MAX)).contains(&available) {
                return None;
            }
            // Bound both conversions before narrowing. Never allow a
            // saturating cast to silently move a window to another monitor.
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let width = requested.min(available as u32);
            let position =
                f64::from(start) + offset.floor().clamp(0., available - f64::from(width));
            if position + f64::from(width) > f64::from(i32::MAX) {
                return None;
            }
            #[expect(clippy::cast_possible_truncation)]
            Some((position as i32, width))
        };
        let (x, width) = fit(
            self.logical_origin.x,
            spec.logical_size.width,
            g.width,
            at[0],
        )?;
        let (y, height) = fit(
            self.logical_origin.y,
            spec.logical_size.height,
            g.height,
            at[1],
        )?;
        spec.position = Some(LogicalPosition::new(x, y));
        spec.logical_size = LogicalSize::new(width, height);
        Some(spec)
    }
}

impl DockDesktop {
    pub(super) fn locate(&self, origin: WindowId, [x, y]: [f64; 2]) -> Option<Location> {
        let source = self.clients.get(&origin)?;
        let point = [
            f64::from(source.origin_x) + x * source.scale_factor,
            f64::from(source.origin_y) + y * source.scale_factor,
        ];
        let mut clients = self
            .clients
            .iter()
            .filter_map(|(&w, g)| Some((w, g.local(point)?)));
        if let Some((window, local)) = clients.next() {
            // Never reinterpret an ambiguous or unusable client as empty desktop.
            return (origin != window && clients.next().is_none())
                .then_some(Location::Client(window, local));
        }
        let spec = self.floating.as_ref()?;
        let mut areas = self
            .work_areas
            .iter()
            .enumerate()
            .filter_map(|(index, a)| Some((index, a, a.physical.local(point)?)));
        let (index, area, local) = areas.next()?;
        if areas.next().is_some() {
            return None;
        }
        Some(Location::Outside {
            area: index,
            spec: area.place(local, spec.clone())?,
        })
    }
}

// Windows GPUI's calculate_window_rect splits the live non-client extent
// across both edges (the odd pixel goes to the far edge). Remove just that
// measured decoration and allow one physical pixel per edge for rounding.
#[cfg(any(windows, test))]
pub(super) fn measured_axis(
    outer: [i32; 2],
    client: [i32; 2],
    (origin, length): (i32, u32),
    work_end: i32,
    dpi: u32,
) -> bool {
    let span = i64::from(client[1]) - i64::from(client[0]);
    let border = i64::from(outer[1]) - i64::from(outer[0]) - span;
    if dpi == 0 || length == 0 || span <= 0 || border < 0 {
        return false;
    }
    let left = i64::from(outer[0]) + border / 2;
    let right = left + span;
    let within_pixel = |actual: i64, logical: i128| {
        (i128::from(actual) * 96).abs_diff(logical * i128::from(dpi)) <= 96
    };
    left >= 0
        && right <= i64::from(work_end)
        && within_pixel(left, i128::from(origin))
        && within_pixel(right, i128::from(origin) + i128::from(length))
}

#[cfg(test)]
mod placement_tests {
    use super::measured_axis;

    #[test]
    fn measured_primary_dock_accepts_decoration_not_default_or_clipped_placement() {
        // At 150%: logical 20..100 => physical 30..150. Odd frame = 15px.
        let fits = |outer, work_end| measured_axis(outer, [0, 120], (20, 80), work_end, 144);
        assert!(fits([23, 158], 150));
        assert!(fits([22, 157], 150)); // one pixel of quantization
        assert!(!fits([25, 160], 200));
        assert!(!fits([23, 158], 149)); // work area shrank
        assert!(!fits([40, 100], 200)); // impossible negative frame size
        assert!(!measured_axis([23, 158], [0, 120], (20, 80), 200, 96));
        assert!(!measured_axis(
            [0, 1],
            [0, 1],
            (i32::MAX, u32::MAX),
            i32::MAX,
            u32::MAX
        ));
    }
}
