//! Dialog answers enter through GPUI's simulated platform, not the scenario
//! runner. Only the production driver's deferred callback is an outcome.
use std::cell::RefCell;
use std::rc::Rc;

use ruviform_ui::dialog::{
    ConfirmationDialogAnswer, ConfirmationDialogRequest, LocalDialogError, PathDialogAnswer,
    PathDialogRequest,
};
use ruviform_ui_gpui::ViewMountPin;

use super::{GpuiGuiTest, ScenarioTarget, SemanticGuiTest, button, mount};

fn pin(target: &ScenarioTarget) -> ViewMountPin {
    ViewMountPin::new(
        target.window,
        target.view,
        target.attach_epoch,
        target.generation,
    )
}

#[test]
fn local_dialog_observer_routes_only_pending_path_picker_to_its_session() {
    let mut gui = GpuiGuiTest::new();
    let other = GpuiGuiTest::new();
    let target = mount(&mut gui, button(), 1);
    let replies = Rc::new(RefCell::new(Vec::new()));
    let root = std::env::current_dir().unwrap();
    let paths = vec![root.join("two"), root.join("one")];

    for response in [Some(paths.clone()), None] {
        let out = Rc::clone(&replies);
        gui.observer()
            .driver()
            .queue_open_paths(pin(&target), PathDialogRequest::Files, move |result| {
                out.borrow_mut().push(result);
            })
            .unwrap();
        assert!(!gui.observer().simulate_local_path_reply(None).unwrap());
        gui.settle().unwrap();
        assert!(!other.observer().simulate_local_path_reply(None).unwrap());
        assert!(
            !gui.observer()
                .simulate_local_confirmation_button("Apply")
                .unwrap()
        );
        assert!(gui.observer().simulate_local_path_reply(response).unwrap());
        assert!(!gui.observer().simulate_local_path_reply(None).unwrap());
        gui.settle().unwrap();
    }
    assert_eq!(
        *replies.borrow(),
        [
            Ok(PathDialogAnswer::Selected(paths)),
            Ok(PathDialogAnswer::Cancelled)
        ]
    );
}

#[test]
fn local_dialog_observer_named_confirmation_requires_live_owner_on_delivery() {
    let mut gui = GpuiGuiTest::new();
    let target = mount(&mut gui, button(), 1);
    let replies = Rc::new(RefCell::new(Vec::new()));
    let request = ConfirmationDialogRequest::new(
        "Apply changes?".into(),
        "Current selection only".into(),
        "Apply".into(),
        "Keep".into(),
    )
    .unwrap();

    for (caption, detach) in [("Keep", false), ("Apply", false), ("Apply", true)] {
        let out = Rc::clone(&replies);
        gui.observer()
            .driver()
            .queue_confirmation(pin(&target), request.clone(), move |result| {
                out.borrow_mut().push(result);
            })
            .unwrap();
        assert!(
            !gui.observer()
                .simulate_local_confirmation_button(caption)
                .unwrap()
        );
        gui.settle().unwrap();
        assert!(!gui.observer().simulate_local_path_reply(None).unwrap());
        assert!(
            gui.observer()
                .simulate_local_confirmation_button(caption)
                .unwrap()
        );
        if detach {
            gui.detach_view(target.window, "owner removed").unwrap();
        }
        gui.settle().unwrap();
    }
    assert_eq!(
        *replies.borrow(),
        [
            Ok(ConfirmationDialogAnswer::Cancelled),
            Ok(ConfirmationDialogAnswer::Confirmed),
            Err(LocalDialogError::MountMismatch)
        ]
    );
}
