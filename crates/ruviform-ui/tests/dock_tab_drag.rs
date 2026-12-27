//! External consumer: projected components, current-frame measurements,
//! `ViewHost` command transport, then the public reducer and re-projection.
use ruviform_ui::{
    Axis, DockNode, DockProjection, DockTree, DockView, DockWorkspace, LogicalRect, ViewInstanceId,
    WindowId,
    behavior::CommandIntent,
    dock::{PaintedDockLeaf, TabDrag},
    view::{
        A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec,
        NativeSlotSpec, ViewEvent, ViewHost,
    },
};

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}
fn win(n: u64) -> WindowId {
    WindowId::new(n).unwrap()
}

fn workspace(window: WindowId) -> DockWorkspace {
    let mut ws = DockWorkspace::new();
    let node = DockNode::split(
        Axis::Horizontal,
        0.5,
        vec![
            DockNode::tabs(vec![id(1), id(2), id(3)], 0).unwrap(),
            DockNode::tabs(vec![id(4), id(5)], 0).unwrap(),
        ],
    )
    .unwrap();
    ws.register_window(window);
    ws.attach_tree(window, DockTree::new(node).unwrap())
        .unwrap();
    ws
}

fn projection(
    ws: &DockWorkspace,
    w: WindowId,
    generation: u64,
    native: Option<u64>,
) -> DockProjection {
    DockProjection::build(ws, w, "qa", |view| {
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
            title: format!("View {view}"),
            body,
        })
    })
    .unwrap()
    .unwrap()
    .with_tab_drag(generation)
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> LogicalRect {
    LogicalRect {
        x,
        y,
        width,
        height,
    }
}

fn measure(p: &DockProjection, leaf: usize, body: LogicalRect) -> Option<PaintedDockLeaf> {
    let ComponentSpec::Split(s) = &p.spec().root else {
        panic!()
    };
    let ComponentSpec::DockTabs { tabs, drag } = &s.children[leaf] else {
        panic!()
    };
    let x = if leaf == 0 { 0. } else { 200. };
    let headers = (0..3)
        .take(tabs.tabs.len())
        .map(|i| rect(x + f64::from(i) * 50., 0., 50., 20.))
        .collect();
    PaintedDockLeaf::measured(
        &tabs.key,
        &tabs.selection.as_ref().unwrap().target,
        drag,
        rect(x, 0., 200., 20.),
        headers,
        body,
    )
}

fn frame(p: &DockProjection) -> Vec<PaintedDockLeaf> {
    vec![
        measure(p, 0, rect(0., 20., 200., 100.)).unwrap(),
        measure(p, 1, rect(200., 20., 200., 100.)).unwrap(),
    ]
}

fn begin(frame: &[PaintedDockLeaf]) -> TabDrag {
    TabDrag::begin(
        frame,
        &ComponentKey::from("dock:2:qa:w1:tabs:0"),
        1,
        [75., 10.],
    )
    .unwrap()
}

fn release(
    p: &DockProjection,
    frame: &[PaintedDockLeaf],
    drag: TabDrag,
    at: [f64; 2],
) -> Option<CommandIntent> {
    let mut h = ViewHost::new(id(100), AttachEpoch::new(1));
    h.mount(p.spec().clone()).unwrap();
    let generation = h.generation();
    let sent = drag.release(frame, at, &mut h, generation).unwrap();
    let mut intents = h.drain_events().into_iter().filter_map(|e| match e {
        ViewEvent::Intent { intent, .. } => Some(intent),
        _ => None,
    });
    let next = intents.next();
    assert_eq!(sent, next.is_some());
    assert!(intents.next().is_none());
    next
}

#[test]
fn every_zone_including_corner_ties_matches_its_preview_and_result() {
    for (point, preview, moved, top_bottom) in [
        ([240., 70.], rect(200., 20., 100., 100.), 0, false), // exactly 20%
        ([380., 30.], rect(300., 20., 100., 100.), 1, false), // right before top
        ([220., 110.], rect(200., 20., 100., 100.), 0, false), // left before bottom
        ([230., 25.], rect(200., 20., 200., 50.), 0, true),   // nearest wins
        ([300., 110.], rect(200., 70., 200., 50.), 1, true),
        ([300., 70.], rect(200., 20., 200., 100.), 2, false),
    ] {
        let mut ws = workspace(win(1));
        let mut p = projection(&ws, win(1), 9, None);
        let frame = frame(&p);
        let mut drag = begin(&frame);
        assert!(drag.advance(&frame, point));
        assert_eq!(drag.preview(), Some(preview));
        let command = release(&p, &frame, drag, point).unwrap();
        assert_eq!(
            p.apply_tab_drop(&mut ws, win(1), &command).unwrap(),
            Some(id(2))
        );
        assert!(p.apply_tab_drop(&mut ws, win(1), &command).is_err());
        let next = projection(&ws, win(1), 10, None);
        let ComponentSpec::Split(root) = &next.spec().root else {
            panic!()
        };
        let right = &root.children[1];
        let leaf = if moved == 2 {
            right
        } else {
            let ComponentSpec::Split(s) = right else {
                panic!()
            };
            assert_eq!(
                s.axis,
                if top_bottom {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                }
            );
            &s.children[moved]
        };
        let ComponentSpec::DockTabs { tabs, .. } = leaf else {
            panic!()
        };
        assert_eq!(tabs.tabs[tabs.active].child.key().0, "body-v2");
        assert_eq!(ws.owner_of(id(2)), Some(win(1)));
        ws.tree(win(1)).unwrap().validate().unwrap();
    }
}

#[test]
fn either_tab_can_split_its_own_pane_at_each_edge() {
    for (at, preview, axis, before) in [
        (
            [210., 70.],
            rect(200., 20., 100., 100.),
            Axis::Horizontal,
            true,
        ),
        (
            [390., 70.],
            rect(300., 20., 100., 100.),
            Axis::Horizontal,
            false,
        ),
        (
            [300., 25.],
            rect(200., 20., 200., 50.),
            Axis::Vertical,
            true,
        ),
        (
            [300., 115.],
            rect(200., 70., 200., 50.),
            Axis::Vertical,
            false,
        ),
    ] {
        for (index, x, source, other) in [(0, 225., id(4), id(5)), (1, 275., id(5), id(4))] {
            let mut ws = workspace(win(1));
            let mut p = projection(&ws, win(1), 1, None);
            let f = frame(&p);
            let mut drag = TabDrag::begin(&f, f[1].key(), index, [x, 10.]).unwrap();
            assert!(drag.advance(&f, at));
            assert_eq!(drag.preview(), Some(preview));
            let command = release(&p, &f, drag, at).unwrap();
            assert_eq!(
                p.apply_tab_drop(&mut ws, win(1), &command).unwrap(),
                Some(source)
            );
            let DockNode::Split { children, .. } = ws.tree(win(1)).unwrap().root() else {
                panic!()
            };
            let order = if before {
                [source, other]
            } else {
                [other, source]
            };
            let leaves = order.map(|view| DockNode::tabs(vec![view], 0).unwrap());
            assert_eq!(
                children[1],
                DockNode::split(axis, 0.5, leaves.into()).unwrap()
            );
            for view in order {
                assert_eq!(ws.owner_of(view), Some(win(1)));
            }
        }
    }
}

#[test]
fn same_pane_center_and_lone_tab_edge_never_dispatch() {
    for (lone, at) in [(false, [300., 70.]), (true, [210., 70.])] {
        let mut ws = workspace(win(1));
        if lone {
            ws.remove_view(id(5)).unwrap();
        }
        let p = projection(&ws, win(1), 1, None);
        let f = frame(&p);
        let mut drag = TabDrag::begin(&f, f[1].key(), 0, [225., 10.]).unwrap();
        assert!(drag.advance(&f, at));
        assert!(drag.preview().is_none());
        assert!(release(&p, &f, drag, at).is_none());
    }
}

#[test]
fn reorder_uses_midpoints_after_removal_and_noop_never_dispatches() {
    for (x, index) in [
        (1., Some(0)),
        (25., None),
        (68., None),
        (82., None),
        (125., Some(2)),
        (195., Some(2)),
    ] {
        let mut ws = workspace(win(1));
        let mut p = projection(&ws, win(1), 1, None);
        let frame = frame(&p);
        let mut drag = begin(&frame);
        let at = [x, 10.];
        assert!(drag.advance(&frame, at));
        let command = release(&p, &frame, drag, at);
        if let Some(index) = index {
            p.apply_tab_drop(&mut ws, win(1), &command.unwrap())
                .unwrap();
            assert_eq!(ws.tree(win(1)).unwrap().locate(id(2)).unwrap().tab, index);
        } else {
            assert!(command.is_none());
        }
    }
}

#[test]
fn four_pixel_threshold_is_sticky_and_below_it_is_a_regular_click() {
    let mut ws = workspace(win(1));
    let p = projection(&ws, win(1), 1, None);
    let frame = frame(&p);
    for x in [78.99, 79.] {
        let mut drag = begin(&frame);
        assert!(drag.advance(&frame, [x, 10.]));
        let command = release(&p, &frame, drag, [75., 10.]);
        if x < 79. {
            assert_eq!(p.select(&mut ws, &command.unwrap()).unwrap(), Some(id(2)));
        } else {
            assert!(command.is_none());
        }
    }
}

#[test]
fn stale_foreign_hidden_native_and_nonfinite_targets_do_not_dispatch() {
    let ws = workspace(win(1));
    let p = projection(&ws, win(1), 1, None);
    let f = frame(&p);
    let at = [300., 70.];
    for r in [
        rect(200., 20., 0., 100.),
        rect(f64::NAN, 20., 200., 100.),
        rect(0., 0., 1., f64::INFINITY),
    ] {
        assert!(measure(&p, 1, r).is_none());
    }
    for at in [[100., 60.], [400., 70.], [300., 120.], [f64::NAN, 1.]] {
        let mut drag = begin(&f);
        let _ = drag.advance(&f, at);
        assert!(release(&p, &f, drag, at).is_none());
    }
    let mut duplicate = f.clone();
    duplicate.push(f[0].clone());
    assert!(
        TabDrag::begin(
            &duplicate,
            &ComponentKey::from("dock:2:qa:w1:tabs:0"),
            1,
            [75., 10.]
        )
        .is_none()
    );
    let other = workspace(win(2));
    for target in [
        frame(&projection(&other, win(2), 1, None))[1].clone(),
        frame(&projection(&ws, win(1), 2, None))[1].clone(),
        frame(&projection(&ws, win(1), 1, Some(5)))[1].clone(),
        measure(&p, 1, rect(200., 20., 90., 100.)).unwrap(),
    ] {
        let altered = vec![f[0].clone(), target];
        let mut drag = begin(&f);
        assert!(drag.advance(&altered, at));
        assert!(drag.preview().is_none());
        assert!(release(&p, &altered, drag, at).is_none());
    }
    let mut drag = begin(&f);
    assert!(drag.advance(&f, at));
    assert!(!drag.current(&f[..1]));
    let moved = vec![
        f[0].clone(),
        measure(&p, 1, rect(201., 20., 199., 100.)).unwrap(),
    ];
    assert!(!drag.current(&moved));
    assert!(release(&p, &moved, drag, at).is_none());
    let protected = projection(&ws, win(1), 1, Some(3));
    let native_frame = frame(&protected);
    let mut drag = begin(&native_frame);
    assert!(drag.advance(&native_frame, at));
    assert!(release(&protected, &native_frame, drag, at).is_none());
}

#[test]
fn reducer_rechecks_origin_generation_order_and_native_guards() {
    let mut ws = workspace(win(1));
    let mut p = projection(&ws, win(1), 1, None);
    let f = frame(&p);
    let mut drag = begin(&f);
    assert!(drag.advance(&f, [300., 70.]));
    let command = release(&p, &f, drag, [300., 70.]).unwrap();
    let mut next = projection(&ws, win(1), 2, None);
    let mut native = projection(&ws, win(1), 1, Some(5));
    let tree = ws.tree(win(1)).cloned();
    assert!(next.apply_tab_drop(&mut ws, win(1), &command).is_err());
    assert!(native.apply_tab_drop(&mut ws, win(1), &command).is_err());
    assert!(p.apply_tab_drop(&mut ws, win(2), &command).is_err());
    assert_eq!(tree.as_ref(), ws.tree(win(1)));
    ws.move_tab(id(4), 1).unwrap();
    let tree = ws.tree(win(1)).cloned();
    assert!(p.apply_tab_drop(&mut ws, win(1), &command).is_err());
    assert_eq!(tree.as_ref(), ws.tree(win(1)));
}

#[test]
fn new_layout_and_mismatched_preview_cannot_apply_a_late_release() {
    let mut ws = workspace(win(1));
    let mut p = projection(&ws, win(1), 1, None);
    let f = frame(&p);
    let mut drag = begin(&f);
    assert!(drag.advance(&f, [300., 70.]));
    assert!(release(&p, &f, drag, [202., 70.]).is_none());
    let mut drag = begin(&f);
    assert!(drag.advance(&f, [300., 70.]));
    let command = release(&p, &f, drag, [300., 70.]).unwrap();
    ws.set_ratio(win(1), &ruviform_ui::DockPath::root(), 0.25)
        .unwrap();
    let tree = ws.tree(win(1)).cloned();
    assert!(p.apply_tab_drop(&mut ws, win(1), &command).is_err());
    assert_eq!(tree.as_ref(), ws.tree(win(1)));
}

#[test]
fn transferring_source_rejects_the_drop_without_losing_its_token() {
    let mut ws = workspace(win(1));
    let mut p = projection(&ws, win(1), u64::MAX, None);
    let f = frame(&p);
    let mut drag = begin(&f);
    assert!(drag.advance(&f, [300., 70.]));
    let command = release(&p, &f, drag, [300., 70.]).unwrap();
    let token = ws
        .begin_move(id(2), ruviform_ui::DockTarget::Window(win(1)))
        .unwrap();
    let tree = ws.tree(win(1)).cloned();
    assert!(p.apply_tab_drop(&mut ws, win(1), &command).is_err());
    assert_eq!(tree.as_ref(), ws.tree(win(1)));
    ws.abort_move(token).unwrap();
    assert_eq!(
        p.apply_tab_drop(&mut ws, win(1), &command).unwrap(),
        Some(id(2))
    );
}
