//! Real GPUI input-handler and geometry tests on simulated platform windows.
//! These exercise the adapter, not the Windows IME or OS queue.
use super::*;
use crate::render::{EntityInputHandler, ViewPalette};
use gpui::{Keystroke, TestAppContext};
use ruviform_ui::view::ViewSpec;
use serde_json::json;

const ORIGINAL: &str = "A😀\nあ";
fn key() -> ComponentKey {
    "body".into()
}
fn spec(doc: &str, rev: u64, text: &str) -> ViewSpec {
    serde_json::from_value(json!({"root":{"type":"text_area","key":"body","label":"Body","a11y":{},"document_id":doc,"revision":rev,
    "text":text,"read_only":false,"target":"doc","action":"write","history_bytes":1024,"max_bytes":128}})).unwrap()
}
fn host() -> ViewHost {
    let mut h = ViewHost::new(ViewInstanceId::new(12).unwrap(), AttachEpoch::new(1));
    h.mount(spec("origin", 1, ORIGINAL)).unwrap();
    h.drain_events();
    h
}
fn keyevent(key: &'static str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    }
}

#[test]
fn u16_boundaries_and_multi_line_navigation_are_exact() {
    for (b, u) in [(0, 0), (1, 1), (5, 3), (6, 4), (9, 5)] {
        assert_eq!(convert(ORIGINAL, b, true), Some(u));
        assert_eq!(convert(ORIGINAL, u, false), Some(b));
    }
    for u in [2, 6, usize::MAX] {
        assert_eq!(convert(ORIGINAL, u, false), None);
    }
    for b in [2, 3, 4, 7, 8, 10] {
        assert_eq!(convert(ORIGINAL, b, true), None);
    }
    for (i, k, j) in [
        (1, "right", 5),
        (5, "left", 1),
        (5, "down", 9),
        (9, "up", 1),
        (9, "home", 6),
        (0, "end", 5),
        (9, "right", 9),
        (0, "left", 0),
    ] {
        assert_eq!(movement(ORIGINAL, i, k), Some(j));
    }
}

#[gpui::test]
fn mark_is_provisional_until_single_commit_and_undo(cx: &mut TestAppContext) {
    let (view, ref mut cx) = cx.add_window_view(|_, _| {
        RvfView::new(host(), ViewPalette::fallback(), |_| {
            panic!("unexpected intent")
        })
    });
    cx.run_until_parked();
    cx.update(|w, app| {
        view.update(app, |v, cx| {
            w.focus(&v.areas[&key()].focus, cx);
            v.area_edit(
                &key(),
                EditOp::Select(TextSelection { anchor: 5, head: 1 }),
                cx,
            );
            let sel = v.selected_text_range(false, w, cx).unwrap();
            assert_eq!(sel.range, 1..3);
            assert!(sel.reversed);
            v.replace_and_mark_text_in_range(Some(1..2), "bad", None, w, cx);
            assert_eq!(v.marked_text_range(w, cx), None);
            v.replace_and_mark_text_in_range(None, "か😀", Some(1..3), w, cx);
            assert_eq!(v.marked_text_range(w, cx), Some(1..4));
            assert_eq!(v.selected_text_range(false, w, cx).unwrap().range, 2..4);
            v.replace_and_mark_text_in_range(None, "か😀", Some(2..2), w, cx);
            assert_eq!(v.selected_text_range(false, w, cx).unwrap().range, 2..4);
            let mut adjusted = None;
            assert_eq!(
                v.text_for_range(1..4, &mut adjusted, w, cx).unwrap(),
                "か😀"
            );
            assert_eq!(adjusted, Some(1..4));
            v.replace_and_mark_text_in_range(None, "かん", None, w, cx);
            v.area_key_down(&key(), &keyevent("ctrl-enter"), w, cx);
            v.area_key_down(&key(), &keyevent("enter"), w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), ORIGINAL);
            v.replace_text_in_range(None, "漢", w, cx);
            v.unmark_text(w, cx);
            let d = v.host.text_draft(&key()).unwrap();
            assert_eq!(
                (d.text(), d.selection()),
                ("A漢\nあ", TextSelection::caret(4))
            );
            v.area_key_down(&key(), &keyevent("ctrl-z"), w, cx);
            let d = v.host.text_draft(&key()).unwrap();
            assert_eq!(
                (d.text(), d.selection()),
                (ORIGINAL, TextSelection { anchor: 5, head: 1 })
            );
            v.replace_and_mark_text_in_range(None, "消", None, w, cx);
            v.area_key_down(&key(), &keyevent("escape"), w, cx);
            v.unmark_text(w, cx);
            v.replace_text_in_range(None, "", w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), ORIGINAL);
            v.replace_and_mark_text_in_range(None, "字", None, w, cx);
            v.unmark_text(w, cx);
            v.unmark_text(w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), "A字\nあ");
            v.area_key_down(&key(), &keyevent("ctrl-z"), w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), ORIGINAL);
            v.replace_and_mark_text_in_range(None, &"a".repeat(129), None, w, cx);
            assert_eq!(v.marked_text_range(w, cx), None);
        });
    });
}

#[gpui::test]
fn painted_rows_and_keys_share_one_draft_and_send_only_on_explicit_commit(cx: &mut TestAppContext) {
    let out = Rc::new(RefCell::new(Vec::new()));
    let sink = out.clone();
    let (view, ref mut cx) = cx.add_window_view(|_, _| {
        RvfView::new(host(), ViewPalette::fallback(), move |i| {
            sink.borrow_mut().push(i);
        })
    });
    cx.run_until_parked();
    cx.update(|w, app| {
        view.update(app, |v, cx| {
            w.focus(&v.areas[&key()].focus, cx);
            let first = v.area_bounds(w, 0..0).unwrap();
            let second = v.area_bounds(w, 4..4).unwrap();
            assert!(first.top() < second.top());
            assert_eq!(v.character_index_for_point(second.origin, w, cx), Some(4));
            assert_eq!(v.area_bounds(w, 2..2), None);
            v.area_pointer(&key(), second.origin, false, false, w, cx);
            assert_eq!(
                v.host.text_draft(&key()).unwrap().selection(),
                TextSelection::caret(6)
            );
            assert!(v.area_bounds(w, 0..0).is_none(), "stale geometry");
        });
    });
    cx.run_until_parked();
    for k in [
        "up",
        "shift-right",
        "delete",
        "end",
        "enter",
        "backspace",
        "ctrl-z",
        "ctrl-y",
    ] {
        cx.simulate_keystrokes(k);
        cx.run_until_parked();
    }
    assert!(out.borrow().is_empty());
    view.update(cx, |v, _| {
        assert_eq!(v.host.text_draft(&key()).unwrap().text(), "😀\nあ");
    });
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert_eq!(out.borrow().len(), 1);
    let data = serde_json::to_value(&out.borrow()[0]).unwrap();
    assert_eq!(data["params"]["intent"]["params"]["text"], "😀\nあ");
}

#[gpui::test]
fn replacement_and_detach_invalidate_composition_without_affecting_twin(cx: &mut TestAppContext) {
    let (view, ref mut left) =
        cx.add_window_view(|_, _| RvfView::new(host(), ViewPalette::fallback(), |_| panic!()));
    let mut app_copy = left.cx.clone();
    let (twin, ref mut right) = app_copy
        .add_window_view(|_, _| RvfView::new(host(), ViewPalette::fallback(), |_| panic!()));
    left.run_until_parked();
    right.run_until_parked();
    left.update(|w, app| {
        view.update(app, |v, cx| {
            w.focus(&v.areas[&key()].focus, cx);
            v.replace_and_mark_text_in_range(None, "仮", None, w, cx);
            assert_eq!(v.marked_text_range(w, cx), Some(0..1));
            v.update_spec(spec("new", 1, "new"), cx).unwrap();
            v.unmark_text(w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), "new");
        });
    });
    left.run_until_parked_with_frame();
    left.update(|w, app| {
        view.update(app, |v, cx| {
            w.focus(&v.areas[&key()].focus, cx);
            v.replace_and_mark_text_in_range(None, "仮", None, w, cx);
            v.host.detach("transfer");
            v.host.attach();
            v.flush_events(cx);
            v.replace_text_in_range(None, "late", w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), "new");
        });
    });
    right.update(|w, app| {
        twin.update(app, |v, cx| {
            w.focus(&v.areas[&key()].focus, cx);
            assert_eq!(v.marked_text_range(w, cx), None);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), ORIGINAL);
            v.replace_text_in_range(None, "abc", w, cx);
            v.replace_and_mark_text_in_range(None, "仮", None, w, cx);
            v.update_spec(spec("origin", 2, "external"), cx).unwrap();
            assert_eq!(v.marked_text_range(w, cx), None);
            v.replace_text_in_range(None, "late", w, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), "abcA😀\nあ");
        });
    });
}

#[gpui::test]
fn explicit_mark_replacement_blur_and_read_only_are_non_destructive(cx: &mut TestAppContext) {
    let (view, ref mut cx) =
        cx.add_window_view(|_, _| RvfView::new(host(), ViewPalette::fallback(), |_| panic!()));
    cx.run_until_parked();
    cx.update(|window, app| {
        view.update(app, |v, cx| {
            window.focus(&v.areas[&key()].focus, cx);
            v.replace_and_mark_text_in_range(Some(1..3), "仮", None, window, cx);
            v.replace_and_mark_text_in_range(Some(1..2), "仮名", Some(1..2), window, cx);
            assert_eq!(v.area_text(window, 0..5).unwrap(), "A仮名\nあ");
            v.replace_text_in_range(Some(1..3), "漢", window, cx);
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), "A漢\nあ");
            v.area_edit(&key(), EditOp::Undo, cx);
            assert_eq!(
                v.host.text_draft(&key()).unwrap().selection(),
                TextSelection::caret(0)
            );
            v.replace_and_mark_text_in_range(Some(1..3), "消", None, window, cx);
        });
    });
    cx.run_until_parked_with_frame();
    cx.update(Window::blur);
    cx.run_until_parked_with_frame();
    cx.update(|window, app| {
        view.update(app, |v, cx| {
            window.focus(&v.areas[&key()].focus, cx);
            assert!(v.marked_text_range(window, cx).is_none());
            let mut s = spec("origin", 1, ORIGINAL);
            let ruviform_ui::view::ComponentSpec::TextArea(area) = &mut s.root else {
                panic!()
            };
            area.read_only = true;
            v.update_spec(s, cx).unwrap();
            v.replace_text_in_range(None, "refuse", window, cx);
            v.replace_and_mark_text_in_range(None, "refuse", None, window, cx);
            assert!(v.marked_text_range(window, cx).is_none());
            assert_eq!(v.host.text_draft(&key()).unwrap().text(), ORIGINAL);
        });
    });
}
