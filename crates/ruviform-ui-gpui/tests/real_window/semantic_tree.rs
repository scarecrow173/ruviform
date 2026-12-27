//! One virtual X11 or interactive Windows session, using only the
//! application's semantic projection (no pixels, OS input or OS a11y).
#[path = "../../../ruviform-ui-test/tests/support/structure.rs"]
mod structure;

use ruviform_ui::{
    ViewInstanceId, WindowSpec,
    view::{AttachEpoch, ViewHost},
};
use ruviform_ui_gpui::{RealOsGuiTest, RealWindowMount, RealWindowOptions, ViewMount};
use ruviform_ui_test::{
    FakeGuiTest, ScenarioDriver, ScenarioError, SemanticGuiTest, TargetQuery,
    scenario::inspect::InspectGuiTest,
};

#[test]
fn real_os_visible_semantic_tree_agrees_with_fake_on_tab_switch() {
    let _session = super::session::begin();
    let view = ViewInstanceId::new(1).unwrap();
    let mut fake = FakeGuiTest::new();
    let fake_window = fake.open_window();
    fake.mount_view(fake_window, view, structure::spec())
        .unwrap();
    let expected = structure::check(&mut fake, fake_window, view);

    let mount = |id: ViewInstanceId, title: &str| {
        let mut host = ViewHost::new(id, AttachEpoch::new(id.get()));
        host.mount(structure::spec()).unwrap();
        host.drain_events();
        RealWindowMount {
            window: WindowSpec {
                title: title.into(),
                ..WindowSpec::default()
            },
            view: ViewMount { host, theme: None },
        }
    };
    let second = ViewInstanceId::new(2).unwrap();
    RealOsGuiTest::run(
        vec![mount(view, "Inspect test"), mount(second, "Inspect control")],
        RealWindowOptions::default(),
        |gui| {
            assert_eq!(gui.driver(), ScenarioDriver::RealOs);
            let windows = gui.windows();
            assert_eq!(windows.len(), 2);
            let query = TargetQuery::new(windows[0], view);
            let target = gui.resolve_target(&query).unwrap();
            let survivor = gui.resolve_target(&TargetQuery::new(windows[1], second)).unwrap();
            assert_eq!(structure::check(gui, target.window, view), expected);
            assert_eq!(
                serde_json::to_value(gui.inspect_view(&survivor).unwrap()).unwrap(),
                expected[0],
            );

            let mut old = target.clone();
            old.attach_epoch = AttachEpoch::new(99);
            assert!(matches!(gui.inspect_view(&old), Err(ScenarioError::StaleEpoch { .. })));
            old = target.clone();
            old.view = second;
            assert!(matches!(
                gui.inspect_view(&old),
                Err(ScenarioError::NoSuchView { window, view }) if window == target.window && view == second
            ));
            // The second window keeps the platform job loop alive after
            // this one is closed, so only the stale WindowId is rejected.
            gui.request_close(target.window).unwrap();
            assert!(
                ruviform_ui_test::try_settle_until(
                    gui,
                    |gui| Ok(!gui.windows().contains(&target.window)),
                    10,
                )
                .expect("poll for close"),
                "close did not drain within the bound"
            );
            assert!(matches!(
                gui.inspect_view(&target),
                Err(ScenarioError::NoSuchWindow { window }) if window == target.window
            ));
            assert_eq!(
                serde_json::to_value(gui.inspect_view(&survivor).unwrap()).unwrap(),
                expected[0],
            );
        },
    )
    .expect("real-scenario inspection requires a Windows desktop or virtual X11 display");
}
