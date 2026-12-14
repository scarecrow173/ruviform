//! Versioned multi-line editing through the host and Fake adapter.
use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::text_edit::{DraftPhase as Phase, EditOp as Op, TextSelection as Sel};
use ruviform_ui::view::{A11yRole, AttachEpoch, ComponentKey, ViewEvent, ViewHost, ViewSpec};
use ruviform_ui::{ErrorBody, Event, WindowId};
use ruviform_ui_test::{FakeGuiTest, ScenarioError, SemanticGuiTest, TargetQuery};
use serde_json::json;

const ORIGINAL: &str = "A😀\nあ";
const EDITED: &str = "A漢\nあ";
fn key() -> ComponentKey {
    "script".into()
}
fn spec(revision: u64, text: &str) -> ViewSpec {
    serde_json::from_value(json!({"root":{
        "type":"text_area","key":"script","document_id":"doc","revision":revision,
        "text":text,"read_only":false,"target":"project","action":"replace",
        "label":"Script","a11y":{},"max_bytes":9,"history_bytes":1024
    }}))
    .unwrap()
}

fn host() -> ViewHost {
    let mut h = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
    h.mount(spec(1, ORIGINAL)).unwrap();
    h.drain_events();
    h
}
fn edit(h: &mut ViewHost, op: Op) {
    let rev = h.text_draft(&key()).unwrap().revision();
    h.edit_text(h.generation(), &key(), rev, op).unwrap();
}
fn state(h: &ViewHost) -> (&str, Sel, Phase) {
    let d = h.text_draft(&key()).unwrap();
    (d.text(), d.selection(), d.phase())
}
fn replace(h: &mut ViewHost) {
    edit(h, Op::Select(Sel { anchor: 5, head: 1 }));
    edit(h, Op::ReplaceSelection("漢".into()));
}
fn commit(h: &mut ViewHost) -> String {
    edit(h, Op::Commit);
    let mut all=h.drain_events().into_iter().filter_map(|e|match e{
        ViewEvent::Intent{command_id,intent:CommandIntent::Action{target,action,params,..},expect_receipt:true}=>{
            assert_eq!((target.as_str(),action.as_str()),("project","replace"));
            assert_eq!(params,Some(json!({"document_id":"doc","base_revision":"1","text":EDITED,"anchor":4,"head":4})));
            Some(command_id)
        }
        _=>None
    });
    let id = all.next().unwrap();
    assert_eq!(all.next(), None);
    id
}

#[test]
fn utf8_reversed_selection_and_budget_are_atomic() {
    let mut h = host();
    let g = h.generation();
    let node = h.visible_a11y_tree().unwrap();
    assert_eq!((node.role, node.value), (A11yRole::TextBox, None));
    for offset in [2, 3, 4, 7, 8, 10] {
        assert!(
            h.edit_text(g, &key(), 1, Op::Select(Sel::caret(offset)))
                .is_err()
        );
        assert_eq!(state(&h), (ORIGINAL, Sel::caret(0), Phase::Clean));
    }
    edit(&mut h, Op::Commit);
    edit(&mut h, Op::Select(Sel::caret(9)));
    assert!(
        h.edit_text(g, &key(), 1, Op::ReplaceSelection("x".into()))
            .is_err()
    );
    replace(&mut h);
    assert_eq!(state(&h), (EDITED, Sel::caret(4), Phase::Dirty));
    edit(&mut h, Op::Undo);
    assert_eq!(
        state(&h),
        (ORIGINAL, Sel { anchor: 5, head: 1 }, Phase::Clean)
    );
    edit(&mut h, Op::Redo);
    assert_eq!(state(&h), (EDITED, Sel::caret(4), Phase::Dirty));
    edit(&mut h, Op::Undo);
    edit(&mut h, Op::ReplaceSelection(String::new()));
    edit(&mut h, Op::Redo);
    assert_eq!(state(&h).0, "A\nあ");
    assert_eq!(h.drain_events().len(), 0);
    edit(&mut h, Op::Reload);
    let mut smaller = spec(1, ORIGINAL);
    let ruviform_ui::view::ComponentSpec::TextArea(s) = &mut smaller.root else {
        unreachable!()
    };
    s.history_bytes = 1;
    h.update(smaller, g).unwrap();
    replace(&mut h);
    edit(&mut h, Op::Undo);
    assert_eq!(state(&h).0, EDITED);
}

#[test]
fn applied_and_matching_projection_form_a_two_sided_barrier() {
    for order in ["AP", "PA", "AAP", "PPA", "APA", "PAP"] {
        let mut h = host();
        let g = h.generation();
        replace(&mut h);
        let id = commit(&mut h);
        edit(&mut h, Op::Commit);
        assert_eq!(h.drain_events().len(), 0);
        assert!(h.edit_text(g, &key(), 1, Op::Undo).is_err());
        assert!(!h.deliver_event(&Event::result_ok("another", json!({"status":"applied"}))));
        assert!(h.deliver_event(&Event::result_ok(&id, json!({"status":"accepted"}))));
        assert_eq!(state(&h).2, Phase::Pending);
        let mut applied = false;
        let mut projected = false;
        for step in order.chars() {
            if step == 'A' {
                h.deliver_event(&Event::result_ok(&id, json!({"status":"applied"})));
                applied = true;
            } else {
                h.update(spec(2, EDITED), g).unwrap();
                projected = true;
            }
            let complete = applied && projected;
            assert_eq!(
                state(&h),
                (
                    EDITED,
                    Sel::caret(4),
                    if complete {
                        Phase::Clean
                    } else {
                        Phase::Pending
                    }
                )
            );
            assert_eq!(
                h.text_draft(&key()).unwrap().revision(),
                if complete { 2 } else { 1 }
            );
        }
        assert!(h.edit_text(g, &key(), 1, Op::Commit).is_err());
    }
}

#[test]
fn rejection_expiry_detach_and_document_change_do_not_replay() {
    let mut h = host();
    let g = h.generation();
    replace(&mut h);
    let reject = commit(&mut h);
    assert!(h.deliver_event(&Event::result_err(reject, ErrorBody::new("no", "no"))));
    assert_eq!(state(&h).2, Phase::Dirty);
    let expired = commit(&mut h);
    assert!(h.expire_text_commit(&expired));
    let pending = commit(&mut h);
    assert_ne!(expired, pending);
    assert!(!h.deliver_event(&Event::result_ok(expired, json!({"status":"applied"}))));
    let g2 = h.detach("move");
    assert_ne!(g, g2);
    assert!(!h.deliver_event(&Event::result_ok(pending, json!({"status":"applied"}))));
    assert!(h.edit_text(g, &key(), 1, Op::Commit).is_err());
    assert!(h.edit_text(g2, &key(), 1, Op::Commit).is_err());
    h.attach();
    assert_eq!(state(&h).2, Phase::Dirty);
    let old = commit(&mut h);
    let mut replacement = spec(1, "");
    let ruviform_ui::view::ComponentSpec::TextArea(s) = &mut replacement.root else {
        unreachable!()
    };
    s.document_id = "other".into();
    s.read_only = true;
    h.update(replacement, g2).unwrap();
    assert_eq!(state(&h), ("", Sel::caret(0), Phase::Clean));
    assert!(
        h.edit_text(g2, &key(), 1, Op::ReplaceSelection("x".into()))
            .is_err()
    );
    assert!(!h.deliver_event(&Event::result_ok(old, json!({"status":"applied"}))));
    h.unmount();
    assert!(h.text_draft(&key()).is_none());
    h.mount(spec(1, "new")).unwrap();
    assert_eq!(state(&h).0, "new");
}

#[test]
fn divergent_new_revision_requires_reload_and_invalid_updates_are_transactional() {
    let mut h = host();
    let g = h.generation();
    replace(&mut h);
    let id = commit(&mut h);
    for invalid in [spec(0, "old"), spec(1, "wrong"), spec(2, "0123456789")] {
        assert!(h.update(invalid, g).is_err());
        assert_eq!(state(&h), (EDITED, Sel::caret(4), Phase::Pending));
    }
    h.update(spec(2, "other"), g).unwrap();
    h.deliver_event(&Event::result_ok(id, json!({"status":"applied"})));
    assert_eq!(state(&h), (EDITED, Sel::caret(4), Phase::Conflict));
    assert!(h.edit_text(g, &key(), 1, Op::Commit).is_err());
    edit(&mut h, Op::Reload);
    assert_eq!(state(&h), ("other", Sel::caret(0), Phase::Clean));
    assert_eq!(h.text_draft(&key()).unwrap().revision(), 2);
}

#[test]
fn fake_isolates_documents_and_rejects_the_old_attachment() {
    let mut gui = FakeGuiTest::new();
    let view = ViewInstanceId::new(55).unwrap();
    let (w1, w2) = (gui.open_window(), gui.open_window());
    let mut mount = |w: WindowId| {
        gui.mount_view(w, view, spec(1, ORIGINAL)).unwrap();
        gui.resolve_target(&TargetQuery::new(w, view)).unwrap()
    };
    let left = mount(w1);
    let right = mount(w2);
    for op in [
        Op::Select(Sel { anchor: 5, head: 1 }),
        Op::ReplaceSelection("漢".into()),
    ] {
        gui.edit_text(&left, &key(), "doc", 1, op).unwrap();
    }
    assert_eq!(gui.text_draft(&right, &key()).unwrap().text(), ORIGINAL);
    gui.edit_text(&left, &key(), "doc", 1, Op::Commit).unwrap();
    gui.settle().unwrap();
    assert_eq!(gui.drain_intents().len(), 1);
    gui.mount_view(w1, view, spec(1, ORIGINAL)).unwrap();
    assert!(matches!(
        gui.edit_text(&left, &key(), "doc", 1, Op::Commit),
        Err(ScenarioError::StaleEpoch { .. })
    ));
    assert!(
        gui.edit_text(&right, &key(), "wrong", 1, Op::Commit)
            .is_err()
    );
    gui.settle().unwrap();
    assert_eq!(gui.drain_intents().len(), 0);
}

#[test]
fn atomic_range_replacement_restores_previous_caret_and_preserves_multiline_bytes() {
    let mut h = host();
    let g = h.generation();
    edit(&mut h, Op::Select(Sel::caret(9)));
    for bad in [
        Sel { anchor: 1, head: 2 },
        Sel {
            anchor: 10,
            head: 0,
        },
    ] {
        assert!(
            h.edit_text(g, &key(), 1, Op::ReplaceRange(bad, "x".into()))
                .is_err()
        );
    }
    assert_eq!(state(&h), (ORIGINAL, Sel::caret(9), Phase::Clean));
    edit(
        &mut h,
        Op::ReplaceRange(Sel { anchor: 5, head: 1 }, "漢".into()),
    );
    assert_eq!(state(&h), (EDITED, Sel::caret(4), Phase::Dirty));
    edit(&mut h, Op::Undo);
    assert_eq!(state(&h), (ORIGINAL, Sel::caret(9), Phase::Clean));
    edit(
        &mut h,
        Op::ReplaceRange(Sel { anchor: 0, head: 9 }, " \r\n\n ".into()),
    );
    assert_eq!(state(&h), (" \r\n\n ", Sel::caret(5), Phase::Dirty));
    edit(
        &mut h,
        Op::ReplaceRange(Sel { anchor: 5, head: 0 }, String::new()),
    );
    assert_eq!(state(&h), ("", Sel::caret(0), Phase::Dirty));
    assert!(h.drain_events().is_empty());
}

#[test]
fn second_writer_preserves_its_own_draft_without_retrying_a_stale_version() {
    let mut gui = FakeGuiTest::new();
    let view = ViewInstanceId::new(34).unwrap();
    let (w1, w2) = (gui.open_window(), gui.open_window());
    for w in [w1, w2] {
        gui.mount_view(w, view, spec(1, ORIGINAL)).unwrap();
    }
    let left = gui.resolve_target(&TargetQuery::new(w1, view)).unwrap();
    let right = gui.resolve_target(&TargetQuery::new(w2, view)).unwrap();
    for (target, name) in [(&left, "left"), (&right, "right")] {
        gui.edit_text(
            target,
            &key(),
            "doc",
            1,
            Op::ReplaceRange(Sel { anchor: 0, head: 9 }, name.into()),
        )
        .unwrap();
    }
    gui.edit_text(&left, &key(), "doc", 1, Op::Commit).unwrap();
    gui.update_view(w2, view, spec(2, "left")).unwrap();
    let d = gui.text_draft(&right, &key()).unwrap();
    assert_eq!((d.phase(), d.text()), (Phase::Conflict, "right"));
    assert!(gui.edit_text(&right, &key(), "doc", 1, Op::Commit).is_err());
    gui.edit_text(&right, &key(), "doc", 1, Op::Reload).unwrap();
    assert_eq!(gui.text_draft(&right, &key()).unwrap().text(), "left");
    gui.settle().unwrap();
    assert_eq!(gui.drain_intents().len(), 1);
}
