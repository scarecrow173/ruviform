//! The public driver and the real example share the application, not a replay
//! of its expected model transitions. Simulated GPUI events are not OS input.

#[path = "../examples/dock_workbench/app.rs"]
mod app;
use app::{Workbench, id};
use ruviform_ui::behavior::CommandPhase;
use ruviform_ui::dock::PaintedDockLeaf;
use ruviform_ui::{
    DockNode, DockTree, LayoutSnapshot, LogicalRect, WindowDriver, WindowGeometry, WindowId,
};
use ruviform_ui_gpui::{DrawnPlan, GpuiObserver, SimulatedFrame, SimulatedInput as Input};
use ruviform_ui_test::ScenarioTarget;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

struct Session {
    ui: GpuiObserver,
    app: Rc<RefCell<Workbench>>,
    main: WindowId,
    clock: Rc<Cell<Duration>>,
}

fn center(rect: LogicalRect) -> (f64, f64) {
    assert!(rect.width > 0. && rect.height > 0.);
    (rect.x + rect.width / 2., rect.y + rect.height / 2.)
}

fn leaf(frame: &SimulatedFrame, view: u64) -> &PaintedDockLeaf {
    frame
        .leaves
        .iter()
        .find(|leaf| leaf.views().contains(&id(view)))
        .unwrap()
}

fn header(frame: &SimulatedFrame, view: u64) -> LogicalRect {
    let strip = leaf(frame, view);
    strip.headers()[strip.views().iter().position(|v| *v == id(view)).unwrap()]
}

impl Session {
    fn start(mut ui: GpuiObserver) -> Self {
        let clock = Rc::new(Cell::new(Duration::ZERO));
        let now = clock.clone();
        let app = Workbench::open(ui.driver_mut(), move || now.get());
        let main = app.borrow().main;
        let mut run = Self {
            ui,
            app,
            main,
            clock,
        };
        run.settle();
        assert_eq!(run.ui.driver().windows(), [main]);
        run.gain(main, 0);
        run
    }

    fn settle(&mut self) {
        // Action -> create/ready -> commit -> close/drain. No sleep or
        // synthetic success: the following assertions check actual effects.
        for _ in 0..4 {
            self.ui.settle(Workbench::handler(&self.app));
        }
    }

    fn frame(&mut self, window: WindowId) -> SimulatedFrame {
        let obs = self.ui.observe(window).unwrap();
        self.ui
            .inspect_frame(&ScenarioTarget {
                window,
                view: obs.view,
                attach_epoch: obs.attach_epoch,
                generation: obs.generation,
                component: None,
            })
            .unwrap()
    }

    fn send(&mut self, window: WindowId, input: Input) {
        let frame = self.frame(window);
        self.ui.simulate(&frame, input).unwrap();
        self.settle();
    }

    fn click(&mut self, window: WindowId, key: &str) {
        self.send(window, Input::Click(key.into()));
    }

    fn drag(&mut self, start: LogicalRect, (x, y): (f64, f64), cancel: bool) {
        let initial = self.tree(self.main);
        let (sx, sy) = center(start);
        self.send(self.main, Input::MouseDown { x: sx, y: sy });
        self.send(self.main, Input::MouseMove { x, y, held: true });
        assert!(self.frame(self.main).captured);
        assert_eq!(self.tree(self.main), initial, "a preview must not commit");
        if cancel {
            self.send(self.main, Input::Key("escape".into()));
        }
        self.send(self.main, Input::MouseUp { x, y });
        assert!(!self.frame(self.main).captured);
        if cancel {
            assert_eq!(self.tree(self.main), initial);
        }
    }

    fn tree(&self, window: WindowId) -> DockTree {
        self.app
            .borrow()
            .dock
            .borrow()
            .workspace()
            .tree(window)
            .unwrap()
            .clone()
    }

    fn owner(&self) -> WindowId {
        self.app
            .borrow()
            .dock
            .borrow()
            .workspace()
            .owner_of(id(4))
            .unwrap()
    }

    fn gain(&self, window: WindowId, expected: u32) {
        assert_eq!(self.owner(), window);
        assert_eq!(self.tree(window).views().filter(|v| *v == id(4)).count(), 1);
        let label = DrawnPlan::Label {
            text: format!("Gain: +{expected} dB"),
        };
        assert!(
            self.ui
                .drawn(window)
                .unwrap()
                .components
                .iter()
                .any(|c| c.key.0 == "gain" && c.plan == label)
        );
    }
}

#[test]
fn repeat_user_path_with_new_sessions_and_real_mounted_roots() {
    for close in [false, true] {
        let mut s = Session::start(GpuiObserver::new());
        let main = s.main;
        s.click(main, "record");
        s.click(main, "raise");
        s.gain(main, 1);
        assert_eq!(
            s.ui.intents().last().unwrap().params["intent"]["action"],
            "raise"
        );
        let mounted = s.ui.observe(main).unwrap();
        assert_eq!(
            mounted
                .components
                .iter()
                .find(|c| c.key.0 == "raise")
                .unwrap()
                .snapshot
                .phase,
            CommandPhase::Applied
        );
        let frame = s.frame(main);
        let (x, y) = center(header(&frame, 5));
        s.send(main, Input::MouseDown { x, y });
        s.send(main, Input::MouseUp { x, y });
        let active = s.frame(main);
        assert_eq!(active.focused.as_ref(), Some(leaf(&active, 5).key()));
        assert!(active.semantic.mounted.contains(&"raise".into()));
        assert!(
            s.ui.simulate(&active, Input::Click("raise".into()))
                .is_err()
        );
        assert!(
            s.ui.drawn(main)
                .unwrap()
                .components
                .iter()
                .any(|c| c.key.0 == "levels")
        );
        s.send(main, Input::Key("left".into()));
        s.gain(main, 1);

        let old = s.frame(main);
        s.click(main, "move");
        let floating = s.owner();
        assert_ne!(main, floating);
        assert_eq!(s.ui.driver().windows().len(), 2);
        assert!(!s.frame(main).semantic.mounted.contains(&"raise".into()));
        assert!(s.ui.inspect_frame(old.target()).is_err());
        s.gain(floating, 1);
        s.click(floating, "raise");
        s.gain(floating, 2);
        if close {
            s.ui.driver_mut().request_close(floating);
            s.settle();
        } else {
            s.click(floating, "move");
        }
        s.gain(main, 2);
        assert_eq!(s.ui.driver().windows(), [main]);
        assert!(s.ui.driver().destroyed().contains(&floating));
        assert!(
            s.ui.drawn(main)
                .unwrap()
                .components
                .iter()
                .any(|c| matches!(&c.plan, DrawnPlan::Label{text} if text=="Take 1"))
        );
        s.ui.driver_mut().request_close(main);
        s.settle();
        assert!(s.ui.driver().exited());
    }
}

#[test]
fn measured_handles_tabs_cancel_reorder_drop_and_persist() {
    let mut s = Session::start(GpuiObserver::new());
    let main = s.main;
    let f = s.frame(main);
    assert_eq!((f.splitters.len(), f.leaves.len()), (3, 4));
    let boundary = f
        .splitters
        .iter()
        .map(|(_, r)| *r)
        .max_by(|a, b| a.height.total_cmp(&b.height))
        .unwrap();
    let (x, y) = center(boundary);
    let target = (x + 48., y);
    s.drag(boundary, target, true);
    s.drag(boundary, target, false);
    let new_frame = s.frame(main);
    let width = |f: &SimulatedFrame| leaf(f, 1).body().width;
    assert!((width(&new_frame) - width(&f) - 48.).abs() < 1.5);
    let first = header(&new_frame, 4);
    let last = header(&new_frame, 6);
    s.drag(last, (first.x + 2., center(first).1), false);
    let reordered = s.frame(main);
    assert_eq!(leaf(&reordered, 6).views(), [id(6), id(4), id(5)]);
    assert_eq!(s.tree(main).locate(id(6)).unwrap().tab, 0);
    let to = center(leaf(&reordered, 3).body());
    s.drag(header(&reordered, 6), to, true);
    s.drag(header(&reordered, 6), to, false);
    let moved = s.frame(main);
    assert_eq!(leaf(&moved, 3).views(), [id(3), id(6)]);
    assert_eq!(leaf(&moved, 4).views(), [id(4), id(5)]);
    assert!(
        s.ui.drawn(main)
            .unwrap()
            .components
            .iter()
            .any(|c| c.key.0 == "log")
    );
    let tree = s.tree(main);
    assert!(matches!(tree.root(),DockNode::Split{ratio,..} if *ratio>0.22));
    // A known synthetic monitor: roundtrip the edited tree, not OS geometry.
    let snap = LayoutSnapshot::capture(
        &[main],
        &[WindowGeometry {
            x: 0,
            y: 0,
            width: 960,
            height: 640,
            monitor: None,
        }],
        s.app.borrow().dock.borrow().workspace(),
    )
    .unwrap()
    .to_json()
    .unwrap();
    let restored = LayoutSnapshot::from_json(&snap)
        .unwrap()
        .restore(&[])
        .unwrap();
    assert_eq!(restored.placements[0].tree.as_ref(), Some(&tree));
}

#[test]
fn staged_move_with_expired_deadline_does_not_steal_the_view() {
    let mut s = Session::start(GpuiObserver::new());
    let main = s.main;
    s.click(main, "raise");
    let original = s.ui.observe(main).unwrap().attach_epoch;
    let frame = s.frame(main);
    s.ui.simulate(&frame, Input::Click("move".into())).unwrap();
    s.ui.settle(Workbench::handler(&s.app));
    assert!(
        s.app
            .borrow()
            .dock
            .borrow()
            .workspace()
            .is_transferring(id(4))
    );
    assert_eq!(s.owner(), main);
    s.clock.set(Duration::from_secs(5));
    s.settle();
    assert_eq!(s.ui.driver().windows(), [main]);
    assert_eq!(s.ui.observe(main).unwrap().attach_epoch, original);
    s.gain(main, 1);
    s.click(main, "raise");
    s.gain(main, 2);
    s.click(main, "move");
    let floating = s.owner();
    assert_ne!(main, floating);
    s.gain(floating, 2);
}

// Same mounted GPUI windows with a production renderer, not an OS display.
#[cfg(all(feature = "gpui-offscreen-test", target_os = "linux"))]
#[test]
#[ignore = "requires a GPUI offscreen renderer (e.g. Vulkan on Mesa)"]
fn live_pixels_follow_the_gain_in_one_session() {
    use ruviform_ui::LogicalSize;
    use ruviform_ui_test::golden::RgbaImage;

    let mut s = Session::start(GpuiObserver::offscreen().unwrap());
    let main = s.main;
    let viewport = LogicalSize::new(960, 640);
    s.ui.set_offscreen_viewport(main, viewport, 1.0).unwrap();
    // Establish identical hover and focus *before* comparing the two states.
    s.click(main, "raise");
    s.gain(main, 1);
    let body = leaf(&s.frame(main), 4).body();
    let before = s.ui.capture_offscreen(main).unwrap();
    s.click(main, "raise");
    s.gain(main, 2);
    let after = s.ui.capture_offscreen(main).unwrap();
    assert_eq!(before.observation.view, after.observation.view);
    assert_eq!(
        before.observation.attach_epoch,
        after.observation.attach_epoch
    );
    assert!(after.serial > before.serial);
    assert_eq!(after.viewport, viewport);
    let prior = &before.frame.image;
    let next = &after.frame.image;
    assert_eq!((prior.width(), prior.height()), (960, 640));
    assert_eq!((next.width(), next.height()), (960, 640));
    // The button is unchanged. Check for actual differences inside the
    // measured Mixer body, not a different cursor position or another pane.
    let button = "raise".into();
    assert_eq!(
        before.component_image(&button).unwrap(),
        after.component_image(&button).unwrap()
    );
    let mut changed = 0;
    for y in 0..prior.height() {
        for x in 0..prior.width() {
            if prior.pixel(x, y) != next.pixel(x, y) {
                changed += 1;
                let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                assert!((body.x..body.x + body.width).contains(&x));
                assert!((body.y..body.y + body.height).contains(&y));
            }
        }
    }
    assert!(changed > 0, "Gain was updated but pixels were not");
    assert_eq!(RgbaImage::from_png(&next.to_png().unwrap()).unwrap(), *next);
    println!("960x640, Gain +1 -> +2 dB: {changed} changed pixels in Mixer");

    s.click(main, "move");
    let floating = s.owner();
    assert_ne!(main, floating);
    s.gain(floating, 2);
    assert!(
        s.ui.capture_offscreen(main)
            .unwrap()
            .component_image(&button)
            .is_err()
    );
    let detached = s.ui.capture_offscreen(floating).unwrap();
    assert_eq!(detached.observation.window, floating);
    assert!(detached.component_image(&button).is_ok());
    s.click(floating, "move");
    s.gain(main, 2);
    assert!(s.ui.capture_offscreen(floating).is_err());
    assert!(
        s.ui.capture_offscreen(main)
            .unwrap()
            .component_image(&button)
            .is_ok()
    );
}

#[test]
fn invalid_mount_rolls_back_even_after_reserving_a_window() {
    use ruviform_ui::{DockDestination, DockRelocationError, WindowSpec, view::ViewHost};

    let mut s = Session::start(GpuiObserver::new());
    let main = s.main;
    s.click(main, "raise");
    let epoch = s.ui.observe(main).unwrap().attach_epoch;
    let tree = s.tree(main);
    let provisional = {
        let app = s.app.borrow();
        let mut dock = app.dock.borrow_mut();
        let op = dock
            .begin(
                s.ui.driver_mut(),
                id(4),
                DockDestination::Detach(WindowSpec::default()),
                Duration::from_secs(1),
                |view| app.definition(view),
            )
            .unwrap();
        let reserved = op.target();
        // A faulty consumer reuses an old identity for the new pair.
        let result = dock.mount(
            s.ui.driver_mut(),
            op,
            Duration::ZERO,
            |_| ViewHost::new(id(101), epoch),
            |view| app.definition(view),
        );
        assert!(matches!(result, Err(DockRelocationError::InvalidHost)));
        reserved
    };
    s.settle();
    assert_eq!(s.ui.driver().windows(), [main]);
    assert!(
        !s.app
            .borrow()
            .dock
            .borrow()
            .workspace()
            .is_registered(provisional)
    );
    assert_eq!(s.tree(main), tree);
    assert_eq!(s.ui.observe(main).unwrap().attach_epoch, epoch);
    s.gain(main, 1);
    s.click(main, "raise");
    s.gain(main, 2);
}

#[cfg(all(feature = "gpui-offscreen-test", target_os = "linux"))]
#[test]
#[ignore = "requires a GPUI offscreen renderer (e.g. Vulkan on Mesa)"]
fn scaled_themed_preview_is_painted_on_the_eventual_drop_target() {
    use ruviform_ui::LogicalSize;
    use ruviform_ui_theme::{ThemeResolver, TokenDocument};

    let mut s = Session::start(GpuiObserver::offscreen().unwrap());
    let window = s.main;
    let viewport = LogicalSize::new(960, 640);
    s.ui.set_offscreen_viewport(window, viewport, 1.0).unwrap();
    let original = s.ui.capture_offscreen(window).unwrap();
    let doc = TokenDocument::from_json(include_str!(
        "../../ruviform-ui-test/fixtures/themes/audiolens-dark.dtcg.json"
    ))
    .unwrap();
    s.ui.set_offscreen_theme(window, &ThemeResolver::resolve(&[doc], "dark").unwrap())
        .unwrap();
    let themed = s.ui.capture_offscreen(window).unwrap();
    assert_eq!(themed.theme_mode.as_deref(), Some("dark"));
    assert_ne!(original.frame.image, themed.frame.image);
    s.ui.set_offscreen_viewport(window, viewport, 1.5).unwrap();
    let frame = s.frame(window);
    let (sx, sy) = center(header(&frame, 6));
    let (x, y) = center(leaf(&frame, 3).body());
    let tree = s.tree(window);
    s.send(window, Input::MouseDown { x: sx, y: sy });
    let first = s.ui.capture_offscreen(window).unwrap();
    assert_eq!(
        (first.frame.image.width(), first.frame.image.height()),
        (1440, 960)
    );
    s.send(window, Input::MouseMove { x, y, held: true });
    assert!(s.frame(window).captured);
    let preview = s.ui.capture_offscreen(window).unwrap();
    // Only count pixels inside the measured Inspector body. A drop into
    // the center should tint most of that pane, not just the hovered tab.
    let pane = leaf(&frame, 3).body();
    let (mut changed, mut inside) = (0, 0);
    let scale = first.frame.scale_factor;
    for py in 0..first.frame.image.height() {
        for px in 0..first.frame.image.width() {
            let lx = (f64::from(px) + 0.5) / scale;
            let ly = (f64::from(py) + 0.5) / scale;
            if (pane.x..pane.x + pane.width).contains(&lx)
                && (pane.y..pane.y + pane.height).contains(&ly)
            {
                inside += 1;
                if first.frame.image.pixel(px, py) != preview.frame.image.pixel(px, py) {
                    changed += 1;
                }
            }
        }
    }
    assert!(changed > inside / 2);
    println!("Inspector preview: {changed} pixels at 1.5x");
    assert_eq!(s.tree(window), tree);
    s.send(window, Input::MouseUp { x, y });
    assert_eq!(leaf(&s.frame(window), 3).views(), [id(3), id(6)]);
    assert_ne!(
        preview.frame.image,
        s.ui.capture_offscreen(window).unwrap().frame.image
    );
}

#[test]
fn splitting_a_two_tab_pane_keeps_both_views_in_the_workbench() {
    let mut s = Session::start(GpuiObserver::new());
    let main = s.main;
    let initial = s.frame(main);
    s.drag(header(&initial, 6), center(leaf(&initial, 3).body()), false);
    let grouped = s.frame(main);
    assert_eq!(leaf(&grouped, 4).views(), [id(4), id(5)]);
    let body = leaf(&grouped, 4).body();
    let right = (body.x + body.width - 5., center(body).1);
    s.drag(header(&grouped, 4), right, true);
    s.drag(header(&grouped, 4), right, false);
    let split = s.frame(main);
    assert_eq!(leaf(&split, 4).views(), [id(4)]);
    assert_eq!(leaf(&split, 5).views(), [id(5)]);
    assert!(leaf(&split, 4).body().x > leaf(&split, 5).body().x);
    assert_eq!(s.owner(), main);
}

#[test]
fn dropping_at_each_edge_creates_the_expected_painted_neighbor() {
    for (dx, dy) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
        let mut s = Session::start(GpuiObserver::new());
        let main = s.main;
        let initial = s.frame(main);
        let target = leaf(&initial, 3).body();
        let (x, y) = center(target);
        let to = (x + dx * target.width * 0.45, y + dy * target.height * 0.45);
        s.drag(header(&initial, 6), to, false);
        let frame = s.frame(main);
        assert_eq!(frame.leaves.len(), 5);
        let inspector = leaf(&frame, 3);
        let log = leaf(&frame, 6);
        assert_eq!(inspector.views(), [id(3)]);
        assert_eq!(log.views(), [id(6)]);
        let (ix, iy) = center(inspector.body());
        let (lx, ly) = center(log.body());
        assert!((lx - ix) * dx + (ly - iy) * dy > 0.);
        let model = s.tree(main);
        assert_ne!(
            model.locate(id(6)).unwrap().leaf,
            model.locate(id(3)).unwrap().leaf
        );
        assert_eq!(model.views().filter(|v| *v == id(6)).count(), 1);
    }
}

// Supply physical positions for the in-memory platform. The Workbench
// still decides whether to measure and what to do with a release.
mod clients {
    use super::{GpuiObserver, Input, Session, WindowId, Workbench, center, header, id, leaf};
    use ruviform_ui::{DockDestination, DriverEvent, LogicalPosition, LogicalSize, WindowDriver};
    use ruviform_ui_gpui::{DockWorkArea, OsWindowGeometry};

    const OFFSET: i32 = -4096;

    fn start() -> Session {
        let s = Session::start(GpuiObserver::new());
        // Windows uses the same defaults as the no-argument example.
        #[cfg(not(windows))]
        s.app.borrow_mut().enable_cross_window();
        s
    }

    fn tick(s: &mut Session) {
        tick_at(s, Some(OFFSET), vec![work_area()]);
    }

    fn tick_at(s: &mut Session, other: Option<i32>, areas: Vec<DockWorkArea>) {
        let clients =
            s.ui.driver()
                .windows()
                .into_iter()
                .filter_map(|w| {
                    let x = if w == s.main { 0 } else { other? };
                    Some((w, geometry(s, w, x)))
                })
                .collect();
        s.ui.set_simulated_dock_geometry(clients, areas);
        Workbench::handler(&s.app)(DriverEvent::Tick, s.ui.driver_mut());
        s.settle();
    }

    fn geometry(s: &mut Session, w: WindowId, origin_x: i32) -> OsWindowGeometry {
        let [width, height] = s.frame(w).viewport;
        // TestPlatform clients are small, positive and finite.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let geometry = OsWindowGeometry {
            origin_x,
            origin_y: 0,
            width: width.round() as u32,
            height: height.round() as u32,
            scale_factor: 1.,
        };
        geometry
    }

    fn work_area() -> DockWorkArea {
        DockWorkArea {
            physical: OsWindowGeometry {
                origin_x: OFFSET,
                origin_y: 0,
                width: 1920,
                height: 1040,
                scale_factor: 1.,
            },
            logical_origin: LogicalPosition::new(OFFSET, 0),
        }
    }

    fn drag_outside(s: &mut Session, view: u64, x: f64, y: f64) {
        let main = s.main;
        let (sx, sy) = center(header(&s.frame(main), view));
        s.send(main, Input::MouseDown { x: sx, y: sy });
        s.send(main, Input::CapturedMove { x, y });
    }

    #[test]
    fn first_desktop_release_detaches_analyzer_without_a_button_or_second_window() {
        let mut s = start();
        let main = s.main;
        let original = s.tree(main);
        tick(&mut s);
        let (x, y) = (-3800., 240.);
        drag_outside(&mut s, 5, x, y);
        tick(&mut s);
        let Some(DockDestination::Detach(spec)) = s.ui.driver().dock_preview() else {
            panic!("Analyzer should have a floating preview");
        };
        assert_eq!(spec.position, Some(LogicalPosition::new(-3800, 240)));
        assert_eq!(spec.logical_size, LogicalSize::new(480, 320));
        assert_eq!(s.ui.driver().windows(), [main]);
        assert_eq!(s.tree(main), original);
        s.send(main, Input::CapturedUp { x, y });
        tick(&mut s);
        let windows = s.ui.driver().windows();
        assert_eq!(windows.len(), 2);
        let other = windows.into_iter().find(|w| *w != main).unwrap();
        assert!(s.tree(main).locate(id(5)).is_none());
        assert_eq!(leaf(&s.frame(main), 4).views(), [id(4), id(6)]);
        assert_eq!(leaf(&s.frame(other), 5).views(), [id(5)]);
        assert_eq!(
            s.app.borrow().dock.borrow().workspace().owner_of(id(5)),
            Some(other)
        );
        tick(&mut s);
        release(&mut s, other, 5, main, 4);
        tick(&mut s);
        assert_eq!(s.ui.driver().windows(), [main]);
        assert_eq!(leaf(&s.frame(main), 5).views(), [id(4), id(6), id(5)]);
    }

    #[test]
    fn cancelled_ambiguous_or_stale_first_drop_keeps_the_original_view() {
        let mut s = start();
        let main = s.main;
        let original = s.tree(main);
        let (x, y) = (-3800., 240.);
        let mut rescaled = work_area();
        rescaled.physical.scale_factor = 1.5;
        let mut resized = work_area();
        resized.physical.height -= 50;

        tick(&mut s);
        drag_outside(&mut s, 4, x, y);
        assert!(s.ui.driver().dock_preview().is_some());
        s.send(main, Input::Key("escape".into()));
        assert!(!s.frame(main).captured);
        tick(&mut s);
        assert_eq!(s.ui.driver().windows(), [main]);
        assert_eq!(s.tree(main), original);

        tick_at(&mut s, None, vec![work_area(), work_area()]);
        drag_outside(&mut s, 4, x, y);
        assert!(s.ui.driver().dock_preview().is_none());
        s.send(main, Input::CapturedUp { x, y });
        tick_at(&mut s, None, vec![work_area(), work_area()]);
        assert_eq!(s.ui.driver().windows(), [main]);
        assert_eq!(s.tree(main), original);

        for areas in [vec![], vec![rescaled], vec![resized]] {
            tick(&mut s);
            drag_outside(&mut s, 4, x, y);
            assert!(s.ui.driver().dock_preview().is_some());
            s.send(main, Input::CapturedUp { x, y });
            tick_at(&mut s, None, areas);
            assert_eq!(s.ui.driver().windows(), [main]);
            assert_eq!(s.tree(main), original);
        }
        s.click(main, "raise");
        s.gain(main, 1);
    }

    fn open() -> (Session, WindowId) {
        let mut s = start();
        let main = s.main;
        s.click(main, "raise");
        s.click(main, "move");
        let other = s.owner();
        assert_ne!(other, main);
        tick(&mut s);
        (s, other)
    }

    fn release(s: &mut Session, from: WindowId, view: u64, to: WindowId, anchor: u64) {
        // Both clients must register their latest layout before capture starts.
        for window in [from, to] {
            s.ui.simulate_scheduled_frame(window).unwrap();
        }
        let (x, y) = center(header(&s.frame(from), view));
        s.send(from, Input::MouseDown { x, y });
        let target = leaf(&s.frame(to), anchor).body();
        let (mut x, y) = center(target);
        x += f64::from(if from == s.main { OFFSET } else { -OFFSET });
        s.send(from, Input::CapturedMove { x, y });
        tick(s); // an unchanged client measurement must not cancel the preview
        assert_eq!(s.frame(to).dock_highlight, Some(target));
        s.send(from, Input::CapturedUp { x, y });
        assert!(s.tree(from).locate(id(view)).is_some());
    }

    #[test]
    fn two_way_tab_drop_retains_state_and_closes_the_empty_secondary() {
        let (mut s, other) = open();
        let main = s.main;
        release(&mut s, main, 6, other, 4);
        tick(&mut s);
        assert_eq!(leaf(&s.frame(other), 6).views(), [id(4), id(6)]);
        assert!(s.tree(main).locate(id(6)).is_none());
        release(&mut s, other, 6, main, 3);
        tick(&mut s);
        assert_eq!(leaf(&s.frame(main), 3).views(), [id(3), id(6)]);
        s.gain(other, 1);
        s.click(other, "raise");
        release(&mut s, other, 4, main, 5);
        tick(&mut s);
        s.gain(main, 2);
        assert_eq!(s.ui.driver().windows(), [main]);
        assert!(s.ui.driver().destroyed().contains(&other));
    }

    #[test]
    fn final_main_view_rolls_back_and_can_still_accept_a_returning_tab() {
        let (mut s, other) = open();
        let main = s.main;
        for view in [6, 5, 3, 2] {
            release(&mut s, main, view, other, 4);
            tick(&mut s);
            assert!(s.tree(other).locate(id(view)).is_some());
        }
        let last = s.tree(main);
        assert_eq!(last.views().collect::<Vec<_>>(), [id(1)]);
        release(&mut s, main, 1, other, 4);
        tick(&mut s);
        assert_eq!(s.tree(main), last);
        assert_eq!(leaf(&s.frame(main), 1).views(), [id(1)]);
        let (x, y) = (-2300., 240.);
        drag_outside(&mut s, 1, x, y);
        assert!(matches!(
            s.ui.driver().dock_preview(),
            Some(DockDestination::Detach(_))
        ));
        s.send(main, Input::CapturedUp { x, y });
        tick(&mut s);
        assert_eq!(s.ui.driver().windows(), [main, other]);
        assert_eq!(s.tree(main), last);
        tick(&mut s);
        release(&mut s, other, 6, main, 1);
        tick(&mut s);
        assert_eq!(leaf(&s.frame(main), 1).views(), [id(1), id(6)]);
    }

    #[test]
    fn unmeasurable_or_moved_target_discards_the_pending_release() {
        for stale in [None, Some(OFFSET + 24), Some(10)] {
            let (mut s, other) = open();
            let main = s.main;
            let before = s.tree(main);
            release(&mut s, main, 6, other, 4);
            tick_at(&mut s, stale, vec![work_area()]);
            assert_eq!(s.tree(main), before);
            s.gain(other, 1);
            tick(&mut s);
            release(&mut s, main, 6, other, 4);
            tick(&mut s);
            assert!(s.tree(main).locate(id(6)).is_none());
            s.ui.driver_mut().request_close(other);
            s.settle();
            assert_eq!(s.ui.driver().windows(), [main]);
            let (x, y) = center(header(&s.frame(main), 4));
            s.send(main, Input::MouseDown { x, y });
            s.send(main, Input::MouseUp { x, y });
            s.gain(main, 1);
            s.click(main, "raise");
            s.gain(main, 2);
            for n in 1..=6 {
                assert_eq!(s.tree(main).views().filter(|v| *v == id(n)).count(), 1);
            }
        }
    }
}
