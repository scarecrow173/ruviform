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
