//! Ordinary external-authority Dock relocation on two simultaneous real
//! Linux X11 windows. Xvfb is sufficient; no physical input/Windows claim.
//! Independent title+PID XID matching verifies the production's exact
//! per-window geometry and capture, never its own reported identity.
#![cfg(all(
    target_os = "linux",
    feature = "real-scenario",
    not(feature = "gpui-test")
))]

use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec,
    ViewHost, ViewSpec,
};
use ruviform_ui::{
    DockExternalAuthority, DockExternalDecision, DockExternalRelocator, DockExternalRequest,
    DockHostStamp, DockNode, DockRelocationError, DockTarget, DockTree, DockView, DockWorkspace,
    DriverEvent, LogicalPosition, LogicalSize, UiError, ViewInstanceId, WindowDriver, WindowId,
    WindowLifecycle, WindowSpec,
};
use ruviform_ui_gpui::{
    DockDesktop, DockPublishedPair, DockPublishedSource, GpuiDriver, OsWindowGeometry,
    RealOsGuiTest, RealWindowOptions, ViewMount, ViewMountPin,
};
use ruviform_ui_test::scenario::visual::{CaptureOutcome, VisualGuiTest};
use ruviform_ui_test::{SemanticGuiTest, TargetQuery, settle_until};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::xproto::{
        AtomEnum, ClientMessageData, ClientMessageEvent, ConfigureWindowAux, ConnectionExt,
        CreateWindowAux, EventMask, MapState, PropMode, WindowClass,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const SOURCE: &str = "RF2005 external source";
const TARGET: &str = "RF2005 external target";
type Request = Arc<Mutex<Option<(WindowId, [Option<DockHostStamp>; 2])>>>;
type Outcome = Arc<Mutex<Option<(DockPublishedPair, usize)>>>;

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}

fn definition(id: ViewInstanceId) -> DockView {
    let text = match id.get() {
        1 => "1111111111 one",
        2 => "MMMMMMMMMMMMMMMMMMMM moved",
        3 => "3333333333 three",
        _ => unreachable!(),
    };
    DockView {
        title: format!("Tab {id}"),
        body: ComponentSpec::Label(LabelSpec {
            key: ComponentKey(format!("body-{id}")),
            text: text.into(),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

fn open(
    driver: &mut GpuiDriver,
    epochs: &mut AttachEpochAllocator,
    n: u64,
    title: &str,
    x: i32,
    body: u64,
) -> Result<WindowId, UiError> {
    let mut host = ViewHost::new(id(n), epochs.mint());
    host.mount(ViewSpec {
        root: definition(id(body)).body,
    })
    .unwrap();
    driver.create_view_window(
        &WindowSpec {
            title: title.into(),
            position: Some(LogicalPosition::new(x, 60)),
            logical_size: LogicalSize::new(420, 240),
            ..WindowSpec::default()
        },
        ViewMount { host, theme: None },
    )
}

struct App {
    workspace: DockWorkspace,
    dock: DockExternalRelocator,
    epochs: AttachEpochAllocator,
    windows: [WindowId; 2],
}

impl App {
    fn setup(driver: &mut GpuiDriver) -> Result<Self, UiError> {
        let mut epochs = AttachEpochAllocator::new();
        let windows = [
            open(driver, &mut epochs, 101, SOURCE, 50, 2)?,
            open(driver, &mut epochs, 102, TARGET, 570, 3)?,
        ];
        let mut workspace = DockWorkspace::new();
        let mut dock = DockExternalRelocator::new("real-external");
        for (window, (views, active)) in windows
            .into_iter()
            .zip([(vec![id(1), id(2)], 1), (vec![id(3)], 0)])
        {
            workspace.register_window(window);
            workspace
                .attach_tree(
                    window,
                    DockTree::new(DockNode::tabs(views, active).unwrap()).unwrap(),
                )
                .unwrap();
            let projection = dock
                .project(&workspace, window, |v| Some(definition(v)))
                .unwrap()
                .unwrap();
            driver.update_view(window, projection.spec().clone())?;
        }
        Ok(Self {
            workspace,
            dock,
            epochs,
            windows,
        })
    }

    fn queue(
        app: &Rc<RefCell<Self>>,
        driver: &GpuiDriver,
        destination: WindowId,
        endpoints: [Option<DockHostStamp>; 2],
        outcome: Outcome,
    ) {
        let mount = {
            let Self {
                workspace,
                dock,
                epochs,
                windows,
            } = &mut *app.borrow_mut();
            let token = workspace
                .begin_move(id(2), DockTarget::Window(destination))
                .unwrap();
            dock.prepare(
                workspace,
                DockExternalRequest {
                    token,
                    deadline: Duration::from_secs(3),
                    provisional: endpoints[1].is_none(),
                    endpoints,
                },
                |w| {
                    ViewHost::new(
                        id(if w == windows[0] {
                            101
                        } else if w == windows[1] {
                            102
                        } else {
                            103
                        }),
                        epochs.mint(),
                    )
                },
                |v| Some(definition(v)),
            )
            .unwrap()
        };
        let owner = app.clone();
        let done_owner = app.clone();
        let count = Rc::new(std::cell::Cell::new(0));
        let done_count = count.clone();
        let start = std::time::Instant::now();
        let operation = mount.receipt().operation();
        driver.queue_external_dock_commit_with_receipt(
            mount,
            move || start.elapsed(),
            move |permit| {
                let Self {
                    workspace, dock, ..
                } = &mut *owner.borrow_mut();
                match permit {
                    DockExternalAuthority::Commit(permit) => {
                        assert_eq!(workspace.owner_of(id(2)), Some(operation.source()));
                        count.set(count.get() + 1);
                        dock.commit(workspace, permit)
                            .map(DockExternalDecision::Committed)
                    }
                    DockExternalAuthority::Abort(permit) => dock
                        .abort(workspace, permit)
                        .map(DockExternalDecision::Aborted),
                    _ => Err(DockRelocationError::Stale),
                }
            },
            move |result| {
                let pair = result.unwrap();
                assert_eq!(pair.operation, operation);
                let app = done_owner.borrow();
                assert_eq!(app.workspace.owner_of(id(2)), Some(destination));
                assert!(!app.workspace.is_transferring(id(2)));
                assert!(
                    outcome
                        .lock()
                        .unwrap()
                        .replace((pair, done_count.get()))
                        .is_none()
                );
            },
        );
    }
}

fn pin(gui: &mut RealOsGuiTest, window: WindowId, host: u64) -> ViewMountPin {
    let live = stamp(gui, window, host);
    ViewMountPin::new(window, id(host), live.epoch, live.generation)
}

fn stamp(gui: &mut RealOsGuiTest, window: WindowId, view: u64) -> DockHostStamp {
    let live = gui
        .resolve_target(&TargetQuery::new(window, id(view)))
        .unwrap();
    DockHostStamp {
        epoch: live.attach_epoch,
        generation: live.generation,
    }
}

fn assert_mounted(gui: &mut RealOsGuiTest, window: WindowId, host: u64, body: u64, present: bool) {
    let mut query = TargetQuery::new(window, id(host));
    query.component = Some(ComponentKey(format!("body-{}", id(body))));
    assert_eq!(gui.resolve_target(&query).is_ok(), present);
}

fn xid(conn: &RustConnection, root: u32, title: &str) -> u32 {
    let pid = conn
        .intern_atom(false, b"_NET_WM_PID")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let name = conn
        .intern_atom(false, b"_NET_WM_NAME")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    // Support both bare Xvfb and a reparenting WM. Never choose a
    // first-match window: title + PID must yield a unique viewable XID.
    let mut candidates = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        let children = conn.query_tree(parent).unwrap().reply().unwrap().children;
        candidates.extend(&children);
        frontier.extend(children);
        assert!(candidates.len() <= 4096, "bounded X11 enumeration");
    }
    let matches: Vec<_> = candidates
        .into_iter()
        .filter(|w| {
            let pid = conn
                .get_property(false, *w, pid, AtomEnum::CARDINAL, 0, 1)
                .unwrap()
                .reply()
                .unwrap();
            let name = conn
                .get_property(false, *w, name, AtomEnum::ANY, 0, 1024)
                .unwrap()
                .reply()
                .unwrap();
            let attributes = conn.get_window_attributes(*w).unwrap().reply().unwrap();
            let conventional = conn
                .get_property(false, *w, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)
                .unwrap()
                .reply()
                .unwrap();
            pid.value32()
                .is_some_and(|mut ids| ids.next() == Some(std::process::id()))
                && (name.value == title.as_bytes() || conventional.value == title.as_bytes())
                && attributes.map_state == MapState::VIEWABLE
        })
        .collect();
    assert_eq!(matches.len(), 1, "distinct viewable X11 window for {title}");
    matches[0]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Client {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

fn client(conn: &RustConnection, root: u32, xid: u32) -> Client {
    let pos = conn
        .translate_coordinates(xid, root, 0, 0)
        .unwrap()
        .reply()
        .unwrap();
    let size = conn.get_geometry(xid).unwrap().reply().unwrap();
    Client {
        x: i32::from(pos.dst_x),
        y: i32::from(pos.dst_y),
        w: i32::from(size.width),
        h: i32::from(size.height),
    }
}

fn arrange(gui: &mut RealOsGuiTest, conn: &RustConnection, screen: usize, [a, b]: [u32; 2]) {
    let display = &conn.setup().roots[screen];
    let root = display.root;
    let manager = conn
        .intern_atom(false, b"_NET_SUPPORTING_WM_CHECK")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let wm = conn
        .get_property(false, root, manager, AtomEnum::WINDOW, 0, 1)
        .unwrap()
        .reply()
        .unwrap()
        .value32()
        .is_some_and(|mut iter| iter.next().is_some());
    let moveresize = conn
        .intern_atom(false, b"_NET_MOVERESIZE_WINDOW")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    // EWMH 4.2: StaticGravity, x/y/w/h present, pager/test positioning.
    // https://specifications.freedesktop.org/wm/latest/ar01s04.html
    for (xid, x) in [(a, 64), (b, 960)] {
        if wm {
            let message = ClientMessageEvent::new(
                32,
                xid,
                moveresize,
                ClientMessageData::from([0x000a | (0xf << 8) | (0x2 << 12), x, 80, 420, 240]),
            );
            conn.send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                message,
            )
            .unwrap()
            .check()
            .unwrap();
        } else {
            conn.configure_window(
                xid,
                &ConfigureWindowAux::new()
                    .x(i32::try_from(x).unwrap())
                    .y(80)
                    .width(420)
                    .height(240),
            )
            .unwrap()
            .check()
            .unwrap();
        }
    }
    conn.flush().unwrap();
    let valid = || {
        let aa = client(conn, root, a);
        let bb = client(conn, root, b);
        [aa, bb].iter().all(|c| {
            c.x >= 0
                && c.y >= 0
                && c.w > 0
                && c.h > 0
                && c.x + c.w <= i32::from(display.width_in_pixels)
                && c.y + c.h <= i32::from(display.height_in_pixels)
        }) && aa.x + aa.w < bb.x
            && (aa.w, aa.h) == (bb.w, bb.h)
    };
    assert!(
        settle_until(gui, |_| valid(), 60).unwrap(),
        "actual unoccluded client rectangles: {:?} {:?}",
        client(conn, root, a),
        client(conn, root, b)
    );
    println!(
        "actual arranged X11 clients {:?} {:?}",
        client(conn, root, a),
        client(conn, root, b)
    );
    gui.settle().unwrap();
}

struct Frame {
    width: u16,
    height: u16,
    pixels: Vec<[u8; 3]>,
}

fn read_pixels(conn: &RustConnection, screen: usize, xid: u32) -> Frame {
    let geo = conn.get_geometry(xid).unwrap().reply().unwrap();
    assert!(geo.width > 0 && geo.height > 0);
    let (image, visual) = Image::get(conn, xid, 0, 0, geo.width, geo.height).unwrap();
    let visual = conn.setup().roots[screen]
        .allowed_depths
        .iter()
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.visual_id == visual)
        .unwrap();
    let layout = PixelLayout::from_visual_type(*visual).unwrap();
    let pixels = (0..image.height())
        .flat_map(|y| (0..image.width()).map(move |x| (x, y)))
        .map(|(x, y)| {
            let (r, g, b) = layout.decode(image.get_pixel(x, y));
            [r, g, b].map(|channel| u8::try_from(channel >> 8).unwrap())
        })
        .collect::<Vec<_>>();
    assert!(
        pixels.windows(2).any(|pair| pair[0] != pair[1]),
        "not a blank frame"
    );
    Frame {
        width: image.width(),
        height: image.height(),
        pixels,
    }
}

fn changed(before: &Frame, after: &Frame) -> usize {
    assert_eq!((before.width, before.height), (after.width, after.height));
    before
        .pixels
        .iter()
        .zip(&after.pixels)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 16))
        .count()
}

fn atom(conn: &RustConnection, name: &[u8]) -> u32 {
    conn.intern_atom(false, name).unwrap().reply().unwrap().atom
}

// A normal EWMH Dock reserves the first 32 physical px of the actual
// current viewport. The WM, not the test or SDK, calculates work area.
fn window_manager_panel(conn: &RustConnection, root: u32, width: u16) -> u32 {
    let panel = conn.generate_id().unwrap();
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        panel,
        root,
        0,
        0,
        width,
        32,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().background_pixel(0),
    )
    .unwrap()
    .check()
    .unwrap();
    let kind = atom(conn, b"_NET_WM_WINDOW_TYPE");
    let dock = atom(conn, b"_NET_WM_WINDOW_TYPE_DOCK");
    conn.change_property32(PropMode::REPLACE, panel, kind, AtomEnum::ATOM, &[dock])
        .unwrap()
        .check()
        .unwrap();
    for (name, words) in [
        (b"_NET_WM_STRUT".as_slice(), vec![0, 0, 32, 0]),
        (
            b"_NET_WM_STRUT_PARTIAL".as_slice(),
            vec![0, 0, 32, 0, 0, 0, 0, 0, 0, u32::from(width) - 1, 0, 0],
        ),
    ] {
        conn.change_property32(
            PropMode::REPLACE,
            panel,
            atom(conn, name),
            AtomEnum::CARDINAL,
            &words,
        )
        .unwrap()
        .check()
        .unwrap();
    }
    conn.map_window(panel).unwrap().check().unwrap();
    conn.flush().unwrap();
    panel
}

fn current_workarea(conn: &RustConnection, root: u32) -> [u32; 4] {
    let words = |name: &[u8]| {
        conn.get_property(false, root, atom(conn, name), AtomEnum::CARDINAL, 0, 1024)
            .unwrap()
            .reply()
            .unwrap()
            .value32()
            .unwrap()
            .collect::<Vec<_>>()
    };
    let current = words(b"_NET_CURRENT_DESKTOP")[0] as usize;
    words(b"_NET_WORKAREA")[current * 4..current * 4 + 4]
        .try_into()
        .unwrap()
}

fn assert_exact_window(
    gui: &mut RealOsGuiTest,
    conn: &RustConnection,
    screen: usize,
    window: WindowId,
    host: u64,
    xid: u32,
) -> OsWindowGeometry {
    let reference = client(conn, conn.setup().roots[screen].root, xid);
    let measured = gui
        .window_geometry(window)
        .expect("exact Xcb client identity");
    assert_eq!(
        (
            measured.origin_x,
            measured.origin_y,
            measured.width,
            measured.height
        ),
        (
            reference.x,
            reference.y,
            u32::try_from(reference.w).unwrap(),
            u32::try_from(reference.h).unwrap()
        )
    );
    let target = gui
        .resolve_target(&TargetQuery::new(window, id(host)))
        .unwrap();
    let CaptureOutcome::Captured(pixels) = gui.capture_frame(&target).unwrap() else {
        panic!("exact actual X11 capture unavailable for {window}");
    };
    let independent = read_pixels(conn, screen, xid);
    assert_eq!(
        (pixels.width(), pixels.height()),
        (u32::from(independent.width), u32::from(independent.height))
    );
    let (rgba, remainder) = pixels.pixels().as_chunks::<4>();
    let empty: &[u8] = &[];
    assert_eq!(remainder, empty);
    assert_eq!(rgba.len(), independent.pixels.len());
    assert!(
        rgba.iter()
            .zip(&independent.pixels)
            .all(|(a, b)| a[..3] == b[..]),
        "wrong window's X11 RGB readback"
    );
    measured
}

type MeasureResult = Arc<Mutex<Option<Result<DockDesktop, String>>>>;

fn sample_desktop(
    gui: &mut RealOsGuiTest,
    request: &AtomicBool,
    answer: &MeasureResult,
) -> DockDesktop {
    assert!(!request.swap(true, Ordering::AcqRel));
    assert!(settle_until(gui, |_| answer.lock().unwrap().is_some(), 60).unwrap());
    answer.lock().unwrap().take().unwrap().unwrap()
}

fn floating_template() -> WindowSpec {
    WindowSpec {
        title: "RF2029 measured float".into(),
        logical_size: LogicalSize::new(420, 240),
        ..WindowSpec::default()
    }
}

#[test]
fn external_authority_real_x11_two_windows_commit_then_paint() {
    let request: Request = Arc::new(Mutex::new(None));
    let outcome: Outcome = Arc::new(Mutex::new(None));
    let send = request.clone();
    let receive = outcome.clone();
    RealOsGuiTest::run_with_app(
        RealWindowOptions {
            startup_settle_ticks: 600,
            ..RealWindowOptions::default()
        },
        move |driver| {
            let app = Rc::new(RefCell::new(App::setup(driver)?));
            let driver = driver.clone();
            Ok(move |event, _: &mut dyn WindowDriver| {
                if matches!(event, DriverEvent::Tick)
                    && let Some((destination, stamps)) = request.lock().unwrap().take()
                {
                    App::queue(&app, &driver, destination, stamps, outcome.clone());
                }
            })
        },
        |gui, reserved| {
            let [source, target] = reserved else {
                panic!("two actual reservations")
            };
            assert_mounted(gui, *source, 101, 2, true);
            assert_mounted(gui, *target, 102, 3, true);
            let (conn, screen) = x11rb::connect(None).unwrap();
            let root = conn.setup().roots[screen].root;
            let [a, b] = [xid(&conn, root, SOURCE), xid(&conn, root, TARGET)];
            assert_ne!(a, b);
            arrange(gui, &conn, screen, [a, b]);
            let before = [read_pixels(&conn, screen, a), read_pixels(&conn, screen, b)];
            // Demand genuinely different initial payload pixels, then verify
            // both actual windows change after semantic authority commit.
            assert!(changed(&before[0], &before[1]) > 64);
            let endpoints = [
                Some(stamp(gui, *source, 101)),
                Some(stamp(gui, *target, 102)),
            ];
            *send.lock().unwrap() = Some((*target, endpoints));
            assert!(settle_until(gui, |_| receive.lock().unwrap().is_some(), 60).unwrap());
            let (pair, attempts) = receive.lock().unwrap().take().unwrap();
            assert_eq!(
                pair.source,
                DockPublishedSource::Occupied(pin(gui, *source, 101))
            );
            assert_eq!(pair.target, pin(gui, *target, 102));
            let report = pair.report;
            assert_eq!(
                (report.view, report.from, report.to, attempts),
                (id(2), Some(*source), *target, 1)
            );
            assert_mounted(gui, *source, 101, 1, true);
            assert_mounted(gui, *source, 101, 2, false);
            assert_mounted(gui, *target, 102, 2, true);
            let painted = settle_until(
                gui,
                |_| {
                    changed(&before[0], &read_pixels(&conn, screen, a)) > 64
                        && changed(&before[1], &read_pixels(&conn, screen, b)) > 64
                },
                60,
            )
            .unwrap();
            assert!(painted, "both actual client paint deltas must converge");
            assert_eq!(xid(&conn, root, SOURCE), a);
            assert_eq!(xid(&conn, root, TARGET), b);
            println!(
                "two X11 windows {a:#x}/{b:#x}; RGB delta count {}/{}",
                changed(&before[0], &read_pixels(&conn, screen, a)),
                changed(&before[1], &read_pixels(&conn, screen, b))
            );
        },
    )
    .unwrap();
}

fn floating_session(
    driver: &mut GpuiDriver,
    open_float: Arc<AtomicBool>,
    ready: Arc<Mutex<Option<WindowId>>>,
    request: Request,
    outcome: Outcome,
) -> Result<impl FnMut(DriverEvent, &mut dyn WindowDriver) + use<>, UiError> {
    let app = Rc::new(RefCell::new(App::setup(driver)?));
    let mut driver = driver.clone();
    let mut floating = None;
    Ok(move |event, _: &mut dyn WindowDriver| match event {
        DriverEvent::Tick if open_float.swap(false, Ordering::AcqRel) => {
            let desktop = driver
                .refresh_x11_dock_desktop(Some(floating_template()))
                .unwrap();
            let source = app.borrow().windows[0];
            let origin = desktop.clients[&source];
            let local = |x, y| {
                [
                    x - f64::from(origin.origin_x),
                    y - f64::from(origin.origin_y),
                ]
            };
            let other = desktop.clients[&app.borrow().windows[1]];
            assert!(
                desktop
                    .x11_floating_spec(
                        source,
                        local(f64::from(other.origin_x) - 1., f64::from(other.origin_y))
                    )
                    .is_none()
            );
            let spec = desktop
                .x11_floating_spec(source, local(800., 640.))
                .unwrap();
            let window = driver.create_window(&spec).unwrap();
            app.borrow_mut().workspace.register_window(window);
            floating = Some(window);
        }
        DriverEvent::Windowed {
            window,
            event: WindowLifecycle::Ready,
        } if Some(window) == floating => {
            *ready.lock().unwrap() = Some(window);
        }
        DriverEvent::Tick => {
            if let Some((destination, stamps)) = request.lock().unwrap().take() {
                driver
                    .refresh_x11_dock_desktop(Some(floating_template()))
                    .expect("actual WM placement must still be disjoint");
                App::queue(&app, &driver, destination, stamps, outcome.clone());
            }
        }
        _ => {}
    })
}

#[test]
fn measured_x11_semantic_detach_and_redock_without_repositioning() {
    let open_float = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(Mutex::new(None));
    let request: Request = Arc::new(Mutex::new(None));
    let outcome: Outcome = Arc::new(Mutex::new(None));
    let (open, opened) = (open_float.clone(), ready.clone());
    let (send, receive) = (request.clone(), outcome.clone());
    RealOsGuiTest::run_with_app(
        RealWindowOptions {
            startup_settle_ticks: 600,
            ..RealWindowOptions::default()
        },
        move |driver| floating_session(driver, open_float, ready, request, outcome),
        |gui, reserved| {
            let [main, _] = reserved else {
                panic!("two initial clients")
            };
            let (conn, screen) = x11rb::connect(None).unwrap();
            let root = conn.setup().roots[screen].root;
            let [a, b] = [xid(&conn, root, SOURCE), xid(&conn, root, TARGET)];
            arrange(gui, &conn, screen, [a, b]);
            let before = read_pixels(&conn, screen, a);
            open.store(true, Ordering::Release);
            assert!(settle_until(gui, |_| opened.lock().unwrap().is_some(), 120).unwrap());
            let float = opened.lock().unwrap().take().unwrap();
            let c = xid(&conn, root, &floating_template().title);
            assert!(![a, b].contains(&c));
            let actual = client(&conn, root, c);
            let empty = read_pixels(&conn, screen, c);
            let [x, y, w, h] = current_workarea(&conn, root).map(|v| i32::try_from(v).unwrap());
            assert!(
                actual.x >= x
                    && actual.y >= y
                    && actual.x + actual.w <= x + w
                    && actual.y + actual.h <= y + h
            );
            for other in [a, b].map(|id| client(&conn, root, id)) {
                assert!(
                    actual.x + actual.w <= other.x
                        || other.x + other.w <= actual.x
                        || actual.y + actual.h <= other.y
                        || other.y + other.h <= actual.y
                );
            }
            let publish = |gui: &mut RealOsGuiTest, destination, stamps| {
                *send.lock().unwrap() = Some((destination, stamps));
                assert!(settle_until(gui, |_| receive.lock().unwrap().is_some(), 120).unwrap());
                let (pair, attempts) = receive.lock().unwrap().take().unwrap();
                assert_eq!(attempts, 1);
                assert_eq!(pair.report.view, id(2));
                assert_eq!(pair.report.to, destination);
                assert_eq!(client(&conn, root, c), actual);
                pair
            };
            let initial = stamp(gui, *main, 101);
            let detached = publish(gui, float, [Some(initial), None]);
            assert_eq!(
                detached.source,
                DockPublishedSource::Occupied(pin(gui, *main, 101))
            );
            assert_eq!(detached.target, pin(gui, float, 103));
            assert_mounted(gui, float, 103, 2, true);
            assert!(
                settle_until(
                    gui,
                    |_| changed(&before, &read_pixels(&conn, screen, a)) > 64
                        && changed(&empty, &read_pixels(&conn, screen, c)) > 64,
                    60
                )
                .unwrap()
            );
            assert_exact_window(gui, &conn, screen, float, 103, c);
            let moved = read_pixels(&conn, screen, c);
            let stamps = [Some(stamp(gui, float, 103)), Some(stamp(gui, *main, 101))];
            let returned = publish(gui, *main, stamps);
            assert_eq!(
                returned.source,
                DockPublishedSource::Empty(Some(pin(gui, float, 103)))
            );
            assert_eq!(returned.target, pin(gui, *main, 101));
            assert_mounted(gui, *main, 101, 2, true);
            assert!(
                settle_until(
                    gui,
                    |_| changed(&moved, &read_pixels(&conn, screen, c)) > 64,
                    60
                )
                .unwrap()
            );
            assert_eq!(xid(&conn, root, &floating_template().title), c);
            assert_eq!(client(&conn, root, c), actual);
        },
    )
    .unwrap();
}

#[test]
fn exact_x11_window_identity_and_measured_strut_desktop() {
    let sample = Arc::new(AtomicBool::new(false));
    let measured: MeasureResult = Arc::new(Mutex::new(None));
    let ask = sample.clone();
    let answer = measured.clone();
    RealOsGuiTest::run_with_app(
        RealWindowOptions {
            startup_settle_ticks: 600,
            ..RealWindowOptions::default()
        },
        move |driver| {
            let _app = App::setup(driver)?;
            let driver = driver.clone();
            Ok(move |event, _: &mut dyn WindowDriver| {
                if matches!(event, DriverEvent::Tick) && sample.swap(false, Ordering::AcqRel) {
                    let result = driver.refresh_x11_dock_desktop(Some(floating_template())).map_err(|e| e.to_string());
                    assert!(measured.lock().unwrap().replace(result).is_none());
                }
            })
        },
        |gui, reserved| {
            let [source,target] = reserved else { panic!("two actual WindowIds") };
            let (conn,screen) = x11rb::connect(None).unwrap();
            let displayed=&conn.setup().roots[screen];
            let root=displayed.root;
            let [a,b] = [xid(&conn,root,SOURCE),xid(&conn,root,TARGET)];
            assert_ne!(a,b);
            arrange(gui,&conn,screen,[a,b]);
            let panel = window_manager_panel(&conn, root, displayed.width_in_pixels);
            assert!(settle_until(gui, |_| current_workarea(&conn,root)[1] == 32, 60).unwrap(),
                "WM did not apply the actual panel strut");
            let geometry = [
                assert_exact_window(gui,&conn,screen,*source,101,a),
                assert_exact_window(gui,&conn,screen,*target,102,b),
            ];
            assert_ne!(geometry[0],geometry[1]);
            assert!(changed(&read_pixels(&conn,screen,a),&read_pixels(&conn,screen,b)) > 64);
            let desktop = sample_desktop(gui,&ask,&answer);
            assert_eq!(desktop.clients.len(),2);
            assert_eq!(desktop.clients[source],geometry[0]);
            assert_eq!(desktop.clients[target],geometry[1]);
            let independent = current_workarea(&conn,root);
            let [work] = desktop.work_areas.as_slice() else { panic!("one measured EWMH work area") };
            assert_eq!(independent,[0,32,u32::from(displayed.width_in_pixels),u32::from(displayed.height_in_pixels)-32]);
            assert_eq!((work.physical.origin_x,work.physical.origin_y,work.physical.width,work.physical.height),
                (0,32,independent[2],independent[3]));
            assert_eq!(work.logical_origin, LogicalPosition::new(0,32));
            assert_eq!(desktop.floating,Some(floating_template()));
            assert_eq!(sample_desktop(gui,&ask,&answer),desktop);
            assert!(gui.window_geometry(WindowId::new(u64::MAX).unwrap()).is_err());
            println!("per-XID actual geometry/capture and EWMH strut work area: {geometry:?} {independent:?}");
            let old_target = gui.resolve_target(&TargetQuery::new(*target,id(102))).unwrap();
            gui.request_close(*target).unwrap();
            assert!(settle_until(gui, |gui| !gui.windows().contains(target), 60).unwrap());
            assert!(gui.window_geometry(*target).is_err());
            assert!(!matches!(gui.capture_frame(&old_target),Ok(CaptureOutcome::Captured(_))));
            let remaining = sample_desktop(gui,&ask,&answer);
            assert_eq!(remaining.clients.keys().copied().collect::<Vec<_>>(),[*source]);
            conn.destroy_window(panel).unwrap().check().unwrap();
            conn.flush().unwrap();
            assert!(settle_until(gui, |_| current_workarea(&conn,root)[1] == 0, 60).unwrap());
            let refreshed = sample_desktop(gui,&ask,&answer);
            assert_eq!(refreshed.work_areas[0].physical.origin_y, 0);
            assert_ne!(refreshed.work_areas,remaining.work_areas);
        },
    ).unwrap();
}
