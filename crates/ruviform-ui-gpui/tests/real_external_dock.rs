//! Ordinary external-authority Dock relocation on two simultaneous real
//! Linux X11 windows. Xvfb is sufficient; no physical input/Windows claim.
//! Separate title+PID XID matching avoids the production single-window
//! capture API's deliberately fail-closed ambiguous same-process lookup.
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
    DriverEvent, LogicalPosition, LogicalSize, MoveReport, UiError, ViewInstanceId, WindowDriver,
    WindowId, WindowSpec,
};
use ruviform_ui_gpui::{GpuiDriver, RealOsGuiTest, RealWindowOptions, ViewMount};
use ruviform_ui_test::{SemanticGuiTest, TargetQuery, settle_until};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::xproto::{
        AtomEnum, ClientMessageData, ClientMessageEvent, ConfigureWindowAux, ConnectionExt,
        EventMask, MapState,
    },
    rust_connection::RustConnection,
};

const SOURCE: &str = "RF2005 external source";
const TARGET: &str = "RF2005 external target";
type Request = Arc<Mutex<Option<[Option<DockHostStamp>; 2]>>>;
type Outcome = Arc<Mutex<Option<(MoveReport, usize)>>>;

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
                .begin_move(id(2), DockTarget::Window(windows[1]))
                .unwrap();
            dock.prepare(
                workspace,
                DockExternalRequest {
                    token,
                    deadline: Duration::from_secs(3),
                    provisional: false,
                    endpoints,
                },
                |w| ViewHost::new(id(if w == windows[0] { 101 } else { 102 }), epochs.mint()),
                |v| Some(definition(v)),
            )
            .unwrap()
        };
        let owner = app.clone();
        let done_owner = app.clone();
        let count = Rc::new(std::cell::Cell::new(0));
        let done_count = count.clone();
        let start = std::time::Instant::now();
        driver.queue_external_dock_commit(
            mount,
            move || start.elapsed(),
            move |permit| {
                let Self {
                    workspace,
                    dock,
                    windows,
                    ..
                } = &mut *owner.borrow_mut();
                match permit {
                    DockExternalAuthority::Commit(permit) => {
                        assert_eq!(workspace.owner_of(id(2)), Some(windows[0]));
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
                let report = result.unwrap();
                let app = done_owner.borrow();
                assert_eq!(app.workspace.owner_of(id(2)), Some(app.windows[1]));
                assert!(!app.workspace.is_transferring(id(2)));
                assert!(
                    outcome
                        .lock()
                        .unwrap()
                        .replace((report, done_count.get()))
                        .is_none()
                );
            },
        );
    }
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

#[derive(Debug, Clone, Copy)]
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
                    && let Some(stamps) = request.lock().unwrap().take()
                {
                    App::queue(&app, &driver, stamps, outcome.clone());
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
            *send.lock().unwrap() = Some(endpoints);
            assert!(settle_until(gui, |_| receive.lock().unwrap().is_some(), 60).unwrap());
            let (report, attempts) = receive.lock().unwrap().take().unwrap();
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
