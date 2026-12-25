use super::*;
use crate::render::{ComponentSpec, ViewHost, ViewPalette};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use ruviform_ui::{
    Axis, DockNode, DockProjection, DockTree, DockView, DockWorkspace, Intent, ViewInstanceId,
    WindowId,
    view::{A11ySpec, AttachEpoch, ComponentVisualState, LabelSpec, NativeSlotSpec},
};

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}

fn project(ws: &DockWorkspace, gen_id: u64, native: Option<u64>) -> DockProjection {
    DockProjection::build_with_splitters(
        ws,
        WindowId::new(1).unwrap(),
        "mix",
        gen_id,
        |_| Some([40., 40.]),
        |view| {
            let key = ComponentKey(format!("body-{view}"));
            let visual = ComponentVisualState::default();
            let a11y = A11ySpec::default();
            let body = if Some(view.get()) == native {
                ComponentSpec::NativeSlot(NativeSlotSpec {
                    key,
                    min_size: None,
                    visual,
                    a11y,
                })
            } else {
                ComponentSpec::Label(LabelSpec {
                    key,
                    text: format!("Body {view}"),
                    visual,
                    a11y,
                })
            };
            Some(DockView {
                title: format!("Track {view}"),
                body,
            })
        },
    )
    .unwrap()
    .unwrap()
    .with_tab_drag(gen_id)
}

struct Fixture {
    view: Entity<RvfView>,
    dock: DockWorkspace,
    projection: DockProjection,
    emitted: Rc<RefCell<Vec<Intent>>>,
}

const FIRST: &str = "dock:3:mix:w1:tabs:0-tab-0";
const SECOND: &str = "dock:3:mix:w1:tabs:0-tab-1";
const RIGHT: &str = "dock:3:mix:w1:tabs:1-dock-body";

fn fixture(cx: &mut TestAppContext, native: Option<u64>) -> (Fixture, VisualTestContext) {
    let window = WindowId::new(1).unwrap();
    let tree = DockNode::split(
        Axis::Horizontal,
        0.5,
        vec![
            DockNode::tabs(vec![id(1), id(2)], 0).unwrap(),
            DockNode::tabs(vec![id(3)], 0).unwrap(),
        ],
    )
    .unwrap();
    let mut dock = DockWorkspace::new();
    dock.register_window(window);
    dock.attach_tree(window, DockTree::new(tree).unwrap())
        .unwrap();
    let projection = project(&dock, 7, native);
    let mut host = ViewHost::new(id(99), AttachEpoch::new(1));
    host.mount(projection.spec().clone()).unwrap();
    let emitted = Rc::new(RefCell::new(Vec::<Intent>::new()));
    let sink = emitted.clone();
    let (view, cx) = cx.add_window_view(move |_, _| {
        RvfView::new(host, ViewPalette::fallback(), move |intent| {
            sink.borrow_mut().push(intent);
        })
    });
    cx.run_until_parked();
    (
        Fixture {
            view,
            dock,
            projection,
            emitted,
        },
        cx,
    )
}

impl Fixture {
    fn drag(&self, cx: &mut VisualTestContext, dest: Point<Pixels>) {
        let start = cx.debug_bounds(SECOND).unwrap().center();
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(dest, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(self.emitted.borrow().is_empty());
        assert_eq!(
            self.dock
                .tree(WindowId::new(1).unwrap())
                .unwrap()
                .locate(id(2))
                .unwrap()
                .tab,
            1
        );
    }

    fn preview(&self, cx: &mut VisualTestContext) -> Option<ruviform_ui::LogicalRect> {
        self.view.update(cx, |v, _| {
            v.tab_drag
                .pending
                .borrow()
                .as_ref()
                .and_then(|p| p.gesture.preview())
        })
    }

    fn commit(&mut self, cx: &mut VisualTestContext, dest: Point<Pixels>) {
        assert!(self.preview(cx).is_some());
        up(cx, dest);
        up(cx, dest);
        assert!(self.preview(cx).is_none());
        let commands = self.emitted.borrow();
        assert_eq!(commands.len(), 1);
        let command = serde_json::from_value(commands[0].params["intent"].clone()).unwrap();
        let window = WindowId::new(1).unwrap();
        assert_eq!(
            self.projection
                .apply_tab_drop(&mut self.dock, window, &command)
                .unwrap(),
            Some(id(2))
        );
        assert_eq!(self.dock.owner_of(id(2)), Some(window));
        let tree = self.dock.tree(window).unwrap();
        assert_eq!(tree.views().filter(|&v| v == id(2)).count(), 1);
        tree.validate().unwrap();
        self.projection = project(&self.dock, 8, None);
        self.view.update(cx, |view, cx| {
            view.update_spec(self.projection.spec().clone(), cx)
                .unwrap();
        });
        cx.run_until_parked_with_frame();
    }
}

fn up(cx: &mut VisualTestContext, p: Point<Pixels>) {
    cx.simulate_mouse_up(p, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn reorder_once_preserves_selected_view_and_moves_the_actual_header(cx: &mut TestAppContext) {
    let (mut f, ref mut cx) = fixture(cx, None);
    let b = cx.debug_bounds(FIRST).unwrap();
    let p = point(b.origin.x + px(2.), b.center().y);
    f.drag(cx, p);
    f.commit(cx, p);
    f.view.update(cx, |v, _| {
        let key = ComponentKey::from("dock:3:mix:w1:tabs:0");
        assert_eq!(v.host.observe(&key).unwrap().selected, Some(1));
        let ComponentSpec::DockSplit { split: s, .. } = &v.host.spec().unwrap().root else {
            panic!()
        };
        let ComponentSpec::DockTabs { tabs, .. } = &s.children[0] else {
            panic!()
        };
        assert_eq!(tabs.tabs[0].title, "Track v2");
        assert_eq!(tabs.tabs[1].title, "Track v1");
    });
    assert!(cx.debug_bounds(SECOND).unwrap().origin.x > cx.debug_bounds(FIRST).unwrap().origin.x);
}

#[gpui::test]
fn center_append_activates_moved_body_and_reprojects_strip(cx: &mut TestAppContext) {
    let (mut f, ref mut cx) = fixture(cx, None);
    let p = cx.debug_bounds(RIGHT).unwrap().center();
    f.drag(cx, p);
    f.commit(cx, p);
    assert!(cx.debug_bounds("dock:3:mix:w1:tabs:1-tab-1").is_some());
    f.view.update(cx, |v, _| {
        assert_eq!(
            v.host
                .observe(&ComponentKey::from("dock:3:mix:w1:tabs:1"))
                .unwrap()
                .selected,
            Some(1)
        );
        let visible = v.host.visible_a11y_tree().unwrap();
        assert_eq!(
            visible.children[1].children[1].name.as_deref(),
            Some("Track v2")
        );
        assert_eq!(visible.children[1].children[1].children.len(), 1);
        assert_eq!(visible.children[1].children[0].children.len(), 0);
    });
}

#[gpui::test]
fn edge_drop_renders_two_new_vertical_panes(cx: &mut TestAppContext) {
    let (mut f, ref mut cx) = fixture(cx, None);
    let b = cx.debug_bounds(RIGHT).unwrap();
    let p = point(b.center().x, b.origin.y + px(5.));
    f.drag(cx, p);
    assert!(f.preview(cx).unwrap().height < f64::from(f32::from(b.size.height)));
    f.commit(cx, p);
    let a = cx.debug_bounds("dock:3:mix:w1:split:1-pane-0").unwrap();
    let b = cx.debug_bounds("dock:3:mix:w1:split:1-pane-1").unwrap();
    assert!(a.size.height > px(0.) && b.origin.y >= a.origin.y + a.size.height - px(1.));
}

#[gpui::test]
fn cancel_capture_loss_outside_and_replacement_do_not_select_or_drop(cx: &mut TestAppContext) {
    let (f, ref mut cx) = fixture(cx, None);
    let p = cx.debug_bounds(RIGHT).unwrap().center();
    for case in 0..5 {
        f.drag(cx, p);
        assert!(f.preview(cx).is_some());
        match case {
            0 => cx.simulate_keystrokes("escape"),
            1 => cx.simulate_mouse_move(p, None, Modifiers::default()),
            2 => cx.simulate_mouse_move(
                point(px(-2.), px(-2.)),
                MouseButton::Left,
                Modifiers::default(),
            ),
            3 => f.view.update_in(cx, |_, window, _| {
                assert!(window.captured_hitbox().is_some());
                window.release_pointer();
            }),
            _ => f.view.update(cx, |v, cx| {
                v.update_spec(project(&f.dock, 8, None).spec().clone(), cx)
                    .unwrap();
            }),
        }
        cx.run_until_parked();
        up(cx, p);
        assert!(f.preview(cx).is_none());
        assert!(f.emitted.borrow().is_empty(), "case {case}");
    }
    let start = cx.debug_bounds(SECOND).unwrap().center();
    cx.simulate_click(start, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("left");
    cx.run_until_parked();
    let commands = f.emitted.borrow();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0].params["intent"]["params"]["index"], 1);
    assert_eq!(commands[1].params["intent"]["params"]["index"], 0);
}

#[gpui::test]
fn native_leaf_has_neither_preview_nor_drop_action(cx: &mut TestAppContext) {
    let (f, ref mut cx) = fixture(cx, Some(3));
    let p = cx.debug_bounds(RIGHT).unwrap().center();
    f.drag(cx, p);
    assert!(f.preview(cx).is_none());
    up(cx, p);
    assert!(f.emitted.borrow().is_empty());
}

#[gpui::test]
fn combined_projection_splitter_drag_over_header_is_not_a_tab_drop(cx: &mut TestAppContext) {
    let (mut f, ref mut cx) = fixture(cx, None);
    let pane = cx.debug_bounds("dock:3:mix:w1:split-pane-1").unwrap();
    let start = point(pane.origin.x, pane.center().y);
    let dest = cx.debug_bounds(SECOND).unwrap().center();
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(dest, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(f.preview(cx).is_none());
    up(cx, dest);
    let emitted = f.emitted.borrow();
    assert_eq!(emitted.len(), 1);
    let action = serde_json::from_value(emitted[0].params["intent"].clone()).unwrap();
    let window = WindowId::new(1).unwrap();
    assert_eq!(
        f.projection
            .apply_tab_drop(&mut f.dock, window, &action)
            .unwrap(),
        None
    );
    assert!(
        f.projection
            .resize(&mut f.dock, window, &action)
            .unwrap()
            .unwrap()
            < 0.5
    );
    assert_eq!(f.dock.tree(window).unwrap().locate(id(2)).unwrap().tab, 1);
}
