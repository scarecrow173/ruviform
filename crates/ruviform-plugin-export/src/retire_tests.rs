//! Reply routing is identical for normal teardown and exit normalization.
use super::{HostError, Message, RetireOutcome, Runner, WireReply};

fn replies(r: &mut Runner, seqs: &[u64], expected: Result<(), HostError>) {
    for &seq in seqs {
        let Some(Message::Reply {
            seq: actual,
            instance,
            result,
        }) = r.ready_replies.pop_front()
        else {
            panic!("missing reply")
        };
        assert_eq!((actual, instance), (seq, 5));
        assert_eq!(result, expected.map(|()| WireReply::Ok));
    }
    assert!(r.ready_replies.is_empty());
}

#[test]
fn complete_and_undeliverable_answer_once_without_parking() {
    let mut r = Runner::new(Vec::new());
    for result in [
        RetireOutcome::Complete,
        RetireOutcome::Queued(10),
        RetireOutcome::Undeliverable,
    ] {
        r.finish_destroy(5, result, vec![]);
    }
    assert!(r.pending_retires.is_empty() && r.ready_replies.is_empty());
    r.finish_destroy(5, RetireOutcome::Complete, vec![11, 12]);
    replies(&mut r, &[11, 12], Ok(()));
    r.finish_destroy(5, RetireOutcome::Undeliverable, vec![13, 14]);
    replies(&mut r, &[13, 14], Err(HostError::Ipc));
    assert!(r.pending_retires.is_empty());
}

#[test]
fn reused_handle_orders_by_token_and_late_ack_cannot_change_exit() {
    let mut r = Runner::new(Vec::new());
    r.finish_destroy(5, RetireOutcome::Queued(7), vec![20, 21]);
    r.finish_destroy(5, RetireOutcome::Queued(8), vec![22, 23]);
    r.retire_done(99);
    assert_eq!(r.pending_retires.len(), 2);
    assert!(r.ready_replies.is_empty());
    r.retire_done(8);
    r.retire_done(8);
    replies(&mut r, &[22, 23], Ok(()));
    assert_eq!(r.pending_retires.len(), 1);
    r.normalize_all();
    replies(&mut r, &[20, 21], Err(HostError::Ipc));
    r.retire_done(7);
    r.normalize_all();
    assert!(r.pending_retires.is_empty() && r.ready_replies.is_empty());
}

#[cfg(windows)]
mod windows {
    use super::{HostError, RetireOutcome, Runner, replies};
    use crate::gui::Ui;
    use ruviform_plugin_core::{
        BusDescriptor, ErasedControlPlugin, GuiHandle, GuiKeyEvent, GuiSize, ParamInfo,
        ParentLease, PluginDescriptor, StateCaptureCapability, StateCaptureContext,
        StateCaptureResponse,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Probe(&'static AtomicUsize);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    // No hook may run after a failed send to a dead UI receiver.
    impl ErasedControlPlugin for Probe {
        fn descriptor(&self) -> PluginDescriptor {
            unreachable!()
        }
        fn params(&self) -> &[ParamInfo] {
            unreachable!()
        }
        fn buses(&self) -> Option<&[BusDescriptor]> {
            unreachable!()
        }
        fn init(&mut self) -> Result<(), HostError> {
            unreachable!()
        }
        fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
            unreachable!()
        }
        fn restore_state(&mut self, _: &[u8]) -> Result<(), HostError> {
            unreachable!()
        }
        fn deactivate_control(&mut self) -> Result<(), HostError> {
            unreachable!()
        }
        fn state_capture_capability(&self) -> StateCaptureCapability {
            unreachable!()
        }
        fn begin_state_capture(&mut self, _: StateCaptureContext) -> Result<(), HostError> {
            unreachable!()
        }
        fn capture_state_with_agreement(
            &mut self,
            _: StateCaptureContext,
        ) -> Result<StateCaptureResponse, HostError> {
            unreachable!()
        }
        fn open_gui(&mut self, _: ParentLease) -> Result<GuiHandle, HostError> {
            unreachable!()
        }
        fn close_gui(&mut self) -> Result<(), HostError> {
            unreachable!()
        }
        fn set_gui_size(&mut self, _: GuiSize) -> Result<(), HostError> {
            unreachable!()
        }
        fn set_gui_visibility(&mut self, _: bool) -> Result<(), HostError> {
            unreachable!()
        }
        fn set_gui_parent(&mut self, _: ParentLease) -> Result<(), HostError> {
            unreachable!()
        }
        fn set_gui_focus(&mut self, _: bool) -> Result<(), HostError> {
            unreachable!()
        }
        fn send_gui_key(&mut self, _: GuiKeyEvent) -> Result<(), HostError> {
            unreachable!()
        }
    }

    #[test]
    fn dead_ui_cannot_ack_or_drop_control_on_command_thread() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        let mut r = Runner::new(Vec::new());
        r.gui = Some(Ui::disconnected());
        let outcome = r.retire_control_face(5, Some(Box::new(Probe(&DROPS))), true);
        assert!(matches!(outcome, RetireOutcome::Undeliverable));
        r.finish_destroy(5, outcome, vec![31, 32]);
        r.retire_done(0);
        r.normalize_all();
        r.shutdown_gui();
        replies(&mut r, &[31, 32], Err(HostError::Ipc));
        assert!(r.pending_retires.is_empty());
        assert_eq!(DROPS.load(Ordering::SeqCst), 0);
    }
}
