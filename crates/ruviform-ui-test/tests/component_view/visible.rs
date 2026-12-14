use super::*;
use ruviform_ui::view::{CellValue, VisibleA11yId as Id, VisibleA11yNode};
use ruviform_ui::{ErrorBody, Event};

fn read(host: &mut ViewHost) -> VisibleA11yNode {
    let a = host.visible_a11y_tree().unwrap();
    assert_eq!(host.visible_a11y_tree().as_ref(), Some(&a));
    assert_eq!(intents(host).len(), 0);
    a
}

fn pending_rejection(host: &mut ViewHost) -> Event {
    let mut events = host.drain_events().into_iter().filter_map(|e| match e {
        ViewEvent::Intent { command_id, .. } => Some(command_id),
        _ => None,
    });
    let id = events.next().unwrap();
    assert_eq!(events.next(), None);
    Event::result_err(id, ErrorBody::new("REJECTED", "no"))
}

#[test]
fn visible_tree_follows_tab_and_row_rollback_without_aliases() {
    let mut h = host();
    let fx: serde_json::Value = serde_json::from_str(include_str!(
        "../../fixtures/driver-lab/parity/selection-command.json"
    ))
    .unwrap();
    let mut spec: ViewSpec = serde_json::from_value(fx["view"].clone()).unwrap();
    h.mount(spec.clone()).unwrap();
    h.drain_events();
    let g = h.generation();
    let first = read(&mut h);
    let tabs = &first.children[2];
    assert_eq!(tabs.children.len(), 2);
    assert_eq!(
        tabs.children[0].id,
        Id::Tab(key("mixer_tabs"), key("tab.mixer"))
    );
    assert_eq!(
        tabs.children[0].children[0].id,
        Id::Component(key("mixer.body"))
    );
    assert_eq!(tabs.children[1].children.len(), 0);
    let table = &first.children[0];
    assert_eq!(table.children[0].id, Id::Header(key("jobs")));
    assert_eq!(table.children[0].children[1].id, Id::Column(key("jobs"), 1));
    assert_eq!(
        table.children[3].children[1].id,
        Id::Cell(key("jobs"), 2, 1)
    );
    assert_eq!(table.children[3].children[1].value, None);

    h.select_row(g, &key("jobs"), 1).unwrap();
    let reject = pending_rejection(&mut h);
    assert_eq!(read(&mut h).children[0].children[2].selected, Some(true));
    assert!(h.deliver_event(&reject));
    assert_eq!(read(&mut h), first);

    h.select_tab(g, &key("mixer_tabs"), 1).unwrap();
    let reject = pending_rejection(&mut h);
    let selected = read(&mut h);
    assert_eq!(selected.children[2].children[0].children.len(), 0);
    assert_eq!(
        selected.children[2].children[1].children[0].id,
        Id::Component(key("routing.body"))
    );
    assert!(h.deliver_event(&reject));
    assert_eq!(read(&mut h), first);
    h.select_tab(g, &key("mixer_tabs"), 1).unwrap();
    let late = pending_rejection(&mut h);
    let ComponentSpec::Panel(p) = &mut spec.root else {
        unreachable!()
    };
    let ComponentSpec::Tabs(t) = &mut p.children[2] else {
        unreachable!()
    };
    t.active = 1;
    let ComponentSpec::Table(table) = &mut p.children[0] else {
        unreachable!()
    };
    table.selection = None;
    h.update(spec, g).unwrap();
    h.deliver_event(&late);
    let changed = read(&mut h);
    assert_eq!(changed.children[2], selected.children[2]);
    assert_eq!(changed.children[0].children[2].selected, None);
    h.unmount();
    assert!(h.visible_a11y_tree().is_none());
}

#[test]
fn visible_control_reports_plain_preview_effective_availability_and_bounds() {
    let mut h = host();
    let ComponentSpec::Fader(mut f) = fader("volume", "Level") else {
        unreachable!()
    };
    f.descriptor = ValueDescriptor {
        default_value: Some(10.0),
        ..ValueDescriptor::ranged(0.0, 100.0)
    };
    f.a11y.value_min = Some(500.0);
    f.a11y.value_text = Some("dB".into());
    f.visual.error = Some("warning".into());
    h.mount(ViewSpec {
        root: ComponentSpec::Fader(f.clone()),
    })
    .unwrap();
    let g = h.generation();
    for (input, expected) in [
        (begin("drag"), 10.0),
        (preview("drag", 30.0), 30.0),
        (cancel("drag"), 10.0),
    ] {
        h.dispatch_input(g, &f.key, input).unwrap();
        h.drain_events();
        let n = read(&mut h);
        assert_eq!(n.enabled, Some(true));
        assert_eq!(n.value, Some(CellValue::Number(expected)));
        assert_eq!((n.min, n.max), (Some(0.0), Some(100.0)));
        assert_eq!(n.value_text.as_deref(), Some("dB"));
        assert_eq!(n.error.as_deref(), Some("warning"));
        assert_eq!(h.observe(&f.key).unwrap().committed.unwrap().plain, 10.0);
    }
    for (ro, dis, unsupported) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        f.descriptor.read_only = ro;
        f.descriptor.disabled = dis;
        f.unsupported = unsupported;
        h.update(
            ViewSpec {
                root: ComponentSpec::Fader(f.clone()),
            },
            g,
        )
        .unwrap();
        assert_eq!(read(&mut h).enabled, Some(false));
    }
    f.a11y = A11ySpec::default();
    f.unsupported = false;
    for checked in [false, true] {
        f.descriptor = ValueDescriptor {
            step: Some(1.0),
            default_value: Some(if checked { 1.0 } else { 0.0 }),
            ..ValueDescriptor::ranged(0.0, 1.0)
        };
        h.update(
            ViewSpec {
                root: ComponentSpec::Toggle(f.clone()),
            },
            g,
        )
        .unwrap();
        let n = read(&mut h);
        assert_eq!(n.role, A11yRole::Switch);
        assert_eq!(n.checked, Some(checked));
    }
}
