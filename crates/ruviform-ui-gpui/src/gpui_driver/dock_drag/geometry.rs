//! Client origins and desktop work areas are physical. A monitor's
//! logical origin is independent of its local scale.
use super::{DockDesktop, DockWorkArea, OsWindowGeometry, separate_clients, within_x11_root};
use ruviform_ui::{LogicalPosition, LogicalSize, WindowId, WindowSpec};
use std::collections::BTreeMap;

#[derive(PartialEq)]
pub(super) struct WindowFrame {
    pub(super) visible: [i32; 4],
    pub(super) sizing: [i32; 4],
}

impl WindowFrame {
    fn contains(&self, [x, y]: [f64; 2]) -> bool {
        let [left, top, right, bottom] = self.visible;
        (f64::from(left)..f64::from(right)).contains(&x)
            && (f64::from(top)..f64::from(bottom)).contains(&y)
    }

    fn decoration(&self, client: OsWindowGeometry) -> [f64; 2] {
        let [left, top, right, bottom] = self.sizing;
        let extra = |lo: i32, hi: i32, span: u32| {
            (f64::from(hi) - f64::from(lo) - f64::from(span)).max(0.) / client.scale_factor
        };
        [
            extra(left, right, client.width),
            extra(top, bottom, client.height),
        ]
    }
}

pub(super) type WindowFrames = BTreeMap<WindowId, WindowFrame>;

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
    fn place(
        &self,
        at: [f64; 2],
        decoration: [f64; 2],
        mut spec: WindowSpec,
    ) -> Option<WindowSpec> {
        let g = self.physical;
        let fit = |start: i32, requested: u32, span: u32, offset: f64, extra: f64| {
            let available = (f64::from(span) / g.scale_factor - extra).floor();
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
            decoration[0],
        )?;
        let (y, height) = fit(
            self.logical_origin.y,
            spec.logical_size.height,
            g.height,
            at[1],
            decoration[1],
        )?;
        spec.position = Some(LogicalPosition::new(x, y));
        spec.logical_size = LogicalSize::new(width, height);
        Some(spec)
    }
}

impl DockDesktop {
    /// Resolve a source-local release against a fresh scale-one X11 snapshot
    /// from [`super::GpuiDriver::refresh_x11_dock_desktop`]. This pure query
    /// neither reserves a window nor predicts the WM's actual placement.
    #[cfg(any(target_os = "linux", test))]
    #[must_use]
    pub fn x11_floating_spec(&self, origin: WindowId, at: [f64; 2]) -> Option<WindowSpec> {
        match self.locate(origin, at, true, &WindowFrames::new())? {
            Location::Outside { spec, .. } => Some(spec),
            Location::Client(..) => None,
        }
    }

    fn clear_x11_footprint(&self, spec: &WindowSpec) -> bool {
        let ([area], Some(position)) = (self.work_areas.as_slice(), spec.position) else {
            return false;
        };
        // X11 root dimensions are CARD16. In this single-monitor contract
        // logical and physical origins coincide, even with a panel strut.
        let extent = [u32::from(u16::MAX); 2];
        let work = area.physical;
        let footprint = OsWindowGeometry {
            origin_x: position.x,
            origin_y: position.y,
            width: spec.logical_size.width,
            height: spec.logical_size.height,
            scale_factor: 1.,
        };
        within_x11_root(work, extent)
            && area.logical_origin == LogicalPosition::new(work.origin_x, work.origin_y)
            && within_x11_root(footprint, extent)
            && self.clients.values().all(|&client| {
                within_x11_root(client, extent) && separate_clients(footprint, client)
            })
    }

    pub(super) fn locate(
        &self,
        origin: WindowId,
        [x, y]: [f64; 2],
        measured_x11: bool,
        window_frames: &WindowFrames,
    ) -> Option<Location> {
        let source = self.clients.get(&origin)?;
        let point = [
            f64::from(source.origin_x) + x * source.scale_factor,
            f64::from(source.origin_y) + y * source.scale_factor,
        ];
        let mut clients = self
            .clients
            .iter()
            .filter_map(|(&w, g)| Some((w, g.local(point)?)));
        let hit = clients.next();
        // A title bar or border can cover empty desktop or another client.
        if window_frames
            .iter()
            .any(|(&window, frame)| hit.is_none_or(|(id, _)| id != window) && frame.contains(point))
        {
            return None;
        }
        if let Some((window, local)) = hit {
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
        // Reserve the source's measured decoration in logical units. Check
        // the actual target frame again before publishing the move.
        let decoration = window_frames
            .get(&origin)
            .map_or([0.; 2], |frame| frame.decoration(*source));
        let spec = area.place(local, decoration, spec.clone())?;
        if measured_x11 && !self.clear_x11_footprint(&spec) {
            return None;
        }
        Some(Location::Outside { area: index, spec })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(origin_x: i32, origin_y: i32, width: u32, height: u32) -> OsWindowGeometry {
        OsWindowGeometry {
            origin_x,
            origin_y,
            width,
            height,
            scale_factor: 1.,
        }
    }

    fn restored(visible: [i32; 4]) -> WindowFrame {
        WindowFrame {
            visible,
            sizing: visible,
        }
    }

    #[test]
    fn x11_rejects_post_clamp_intersection_on_either_axis() {
        let source = WindowId::new(1).unwrap();
        let other = WindowId::new(2).unwrap();
        let mut desktop = DockDesktop {
            clients: BTreeMap::from([
                (source, rect(40, 60, 100, 100)),
                (other, rect(640, 660, 100, 100)),
            ]),
            work_areas: vec![DockWorkArea {
                physical: rect(40, 60, 800, 800),
                logical_origin: LogicalPosition::new(40, 60),
            }],
            floating: Some(WindowSpec {
                logical_size: LogicalSize::new(200, 200),
                ..WindowSpec::default()
            }),
        };
        for point in [[799., 600.], [600., 799.], [401., 600.], [600., 401.]] {
            assert!(
                desktop.x11_floating_spec(source, point).is_none(),
                "{point:?}"
            );
            assert!(matches!(
                desktop.locate(source, point, false, &WindowFrames::new()),
                Some(Location::Outside { .. })
            ));
        }
        for point in [[400., 600.], [600., 400.], [799., 200.]] {
            assert!(desktop.x11_floating_spec(source, point).is_some());
        }
        desktop.work_areas.push(desktop.work_areas[0].clone());
        assert!(desktop.x11_floating_spec(source, [400., 600.]).is_none());
        desktop.work_areas.pop();
        desktop.work_areas[0].physical.scale_factor = 1.5;
        assert!(desktop.x11_floating_spec(source, [400., 600.]).is_none());
        desktop.work_areas[0].physical.scale_factor = 1.;
        desktop.work_areas[0].logical_origin.y = 0;
        assert!(desktop.x11_floating_spec(source, [400., 600.]).is_none());
        desktop.work_areas[0].logical_origin.y = 60;
        desktop.clients.get_mut(&other).unwrap().width = u32::MAX;
        assert!(desktop.x11_floating_spec(source, [400., 600.]).is_none());
        desktop.clients.get_mut(&other).unwrap().width = 100;
        desktop.work_areas[0].logical_origin.x = i32::MAX;
        assert!(desktop.x11_floating_spec(source, [400., 600.]).is_none());
    }

    fn adjacent_monitor(origin: WindowId, source: OsWindowGeometry) -> DockDesktop {
        DockDesktop {
            clients: BTreeMap::from([(origin, source)]),
            work_areas: vec![DockWorkArea {
                physical: rect(1920, 0, 1920, 1032),
                logical_origin: LogicalPosition::new(1920, 0),
            }],
            floating: Some(WindowSpec {
                logical_size: LogicalSize::new(480, 320),
                ..WindowSpec::default()
            }),
        }
    }

    #[test]
    fn desktop_corner_reserves_the_visible_frame_without_shrinking_the_hit_area() {
        let origin = WindowId::new(1).unwrap();
        let mut desktop = adjacent_monitor(origin, rect(481, 227, 960, 640));
        let frames = WindowFrames::from([(origin, restored([480, 196, 1442, 868]))]);
        let release = |desktop: &DockDesktop, at| {
            let Some(Location::Outside { spec, .. }) = desktop.locate(origin, at, false, &frames)
            else {
                panic!("expected a desktop drop")
            };
            assert_eq!(spec.logical_size, LogicalSize::new(480, 320));
            spec.position.unwrap()
        };
        assert_eq!(
            release(&desktop, [1695., 169.]),
            LogicalPosition::new(2176, 396)
        );
        // Last pixel inside rcWork, with 2 x 32 physical pixels of decoration.
        assert_eq!(
            release(&desktop, [3358., 804.]),
            LogicalPosition::new(3358, 680)
        );
        assert!(
            desktop
                .locate(origin, [3359., 804.], false, &frames)
                .is_none()
        );
        assert!(
            desktop
                .locate(origin, [3358., 805.], false, &frames)
                .is_none()
        );

        desktop.work_areas[0].physical.scale_factor = 1.5;
        desktop.work_areas[0].logical_origin = LogicalPosition::new(1280, 0);
        assert_eq!(
            release(&desktop, [3358., 804.]),
            LogicalPosition::new(2078, 336)
        );
    }

    #[test]
    fn maximized_resize_borders_reserve_space_without_blocking_the_next_monitor() {
        let origin = WindowId::new(1).unwrap();
        let desktop = adjacent_monitor(origin, rect(0, 23, 1920, 1009));
        let maximized = WindowFrames::from([(
            origin,
            WindowFrame {
                visible: [0, 0, 1920, 1032],
                sizing: [-8, -8, 1928, 1040],
            },
        )]);
        for (at, position) in [
            ([1920., 1.], LogicalPosition::new(1920, 24)),
            ([3810., 987.], LogicalPosition::new(3344, 673)),
        ] {
            let Some(Location::Outside { spec, .. }) =
                desktop.locate(origin, at, false, &maximized)
            else {
                panic!("expected desktop next to a maximized window")
            };
            assert_eq!(spec.position, Some(position));
            assert_eq!(spec.logical_size, LogicalSize::new(480, 320));
        }
    }

    #[test]
    fn measured_clients_frames_and_reserved_work_area_use_existing_routing() {
        let source = WindowId::new(1).unwrap();
        let target = WindowId::new(2).unwrap();
        let mut desktop = DockDesktop {
            clients: BTreeMap::from([
                (source, rect(64, 80, 420, 240)),
                (target, rect(960, 80, 420, 240)),
            ]),
            work_areas: vec![DockWorkArea {
                physical: rect(0, 32, 1920, 1048),
                logical_origin: LogicalPosition::new(0, 32),
            }],
            floating: Some(WindowSpec {
                logical_size: LogicalSize::new(420, 240),
                ..WindowSpec::default()
            }),
        };
        let frames = WindowFrames::from([
            (source, restored([63, 49, 485, 321])),
            (target, restored([959, 49, 1381, 321])),
        ]);
        for point in [[30., -15.], [916., -15.], [895., 20.]] {
            assert!(desktop.locate(source, point, false, &frames).is_none());
        }
        assert!(matches!(
            desktop.locate(source, [916., -32.], false, &frames),
            Some(Location::Outside { .. })
        ));
        // Source-local pointer coordinate -> physical desktop -> target local.
        let no_frames = WindowFrames::new();
        for (x11, bounds) in [(false, &frames), (true, &no_frames)] {
            assert!(matches!(
                desktop.locate(source, [916., 20.], x11, bounds),
                Some(Location::Client(w, [20., 20.])) if w == target
            ));
        }
        // A third window's title bar covers the bottom of the target,
        // even though their clients do not overlap.
        let third = WindowId::new(3).unwrap();
        let mut covered = desktop.clone();
        covered.clients.insert(third, rect(960, 320, 420, 240));
        let mut covering_frames = frames;
        covering_frames.insert(third, restored([959, 289, 1381, 561]));
        assert!(
            covered
                .locate(source, [916., 220.], false, &covering_frames)
                .is_none()
        );
        // Reserved top 32px is not an available floating destination.
        assert!(
            desktop
                .locate(source, [500., -60.], true, &no_frames)
                .is_none()
        );
        let Some(Location::Outside { area, spec }) =
            desktop.locate(source, [700., 420.], true, &no_frames)
        else {
            panic!("usable measured desktop")
        };
        assert_eq!(
            (area, spec.position, spec.logical_size),
            (
                0,
                Some(LogicalPosition::new(764, 500)),
                LogicalSize::new(420, 240)
            )
        );
        // An overlap is ambiguous: never reinterpret it as a float.
        desktop
            .clients
            .insert(WindowId::new(3).unwrap(), rect(960, 80, 420, 240));
        assert!(
            desktop
                .locate(source, [916., 20.], true, &no_frames)
                .is_none()
        );
    }
}
