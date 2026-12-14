//! C3.9. Verify one and only one fallback for the same request.
//! The session state machine here is real on every platform. Only the
//! Windows release lane supplies a real L1 open adapter.
use ruviform_plugin_core::GuiKeyEvent;
use ruviform_plugin_host::{
    AttachMode, EditorCapabilities, EditorOpError, EditorSessionEvent, EditorSessionOps,
    EditorSessionState, EditorSize, OpenOutcome, ParentSlotLease, PluginEditorSession,
    PluginEditorSessionId,
};
use serde_json::{Value, json};

use crate::scenario::{editor_size, events_debug, session_id_json};

struct Recorder<F> {
    open: F,
    calls: Vec<Attempt>,
}

#[derive(Debug, PartialEq)]
struct Attempt {
    id: PluginEditorSessionId,
    lease: ParentSlotLease,
    size: EditorSize,
    mode: AttachMode,
    refusal: Option<EditorOpError>,
}

type Open = Result<EditorCapabilities, EditorOpError>;
type Id = PluginEditorSessionId;

// This is exclusively an open probe; the owning adapter handles close.
impl<F: FnMut(Id, &ParentSlotLease, EditorSize, AttachMode) -> Open> EditorSessionOps
    for Recorder<F>
{
    fn open(
        &mut self,
        id: Id,
        lease: &ParentSlotLease,
        size: EditorSize,
        mode: AttachMode,
    ) -> Open {
        let result = (self.open)(id, lease, size, mode);
        self.calls.push(Attempt {
            id,
            lease: *lease,
            size,
            mode,
            refusal: result.as_ref().err().copied(),
        });
        result
    }
    fn capabilities(&self, _: Id) -> Open {
        Err(EditorOpError::InvalidState)
    }
    fn close(&mut self, _: Id) -> Result<(), EditorOpError> {
        Err(EditorOpError::InvalidState)
    }
    fn set_size(&mut self, _: Id, _: EditorSize) -> Result<(), EditorOpError> {
        Err(EditorOpError::InvalidState)
    }
    fn set_visibility(&mut self, _: Id, _: bool) -> Result<(), EditorOpError> {
        Err(EditorOpError::InvalidState)
    }
    fn reattach(&mut self, _: Id, _: &ParentSlotLease) -> Result<(), EditorOpError> {
        Err(EditorOpError::InvalidState)
    }
    fn set_focus(&mut self, _: Id, _: bool) -> Result<(), EditorOpError> {
        Err(EditorOpError::InvalidState)
    }
    fn send_key(&mut self, _: Id, _: GuiKeyEvent) -> Result<(), EditorOpError> {
        Err(EditorOpError::InvalidState)
    }
}

pub(crate) struct Observed {
    pub(crate) valid: bool,
    pub(crate) degraded: bool,
    pub(crate) metrics: Value,
}

pub(crate) fn observe(
    session: &mut PluginEditorSession,
    open: impl FnMut(Id, &ParentSlotLease, EditorSize, AttachMode) -> Open,
) -> Observed {
    let id = session.id();
    let lease = ParentSlotLease::new(0);
    let size = editor_size();
    let mut probe = Recorder {
        open,
        calls: Vec::new(),
    };
    let outcome = session.open_or_degrade(
        &mut probe,
        &lease,
        size,
        AttachMode::Docked,
        AttachMode::Floating,
    );
    let events = session.drain_events();
    let same_request = probe
        .calls
        .iter()
        .all(|c| c.id == id && c.size == size && c.lease == lease);
    let one_retry = matches!(
        probe.calls.as_slice(),
        [
            Attempt {
                mode: AttachMode::Docked,
                refusal: Some(EditorOpError::Unsupported),
                ..
            },
            Attempt {
                mode: AttachMode::Floating,
                refusal: None,
                ..
            }
        ]
    );
    let degraded = matches!(
        outcome,
        Ok(OpenOutcome::Degraded {
            mode: AttachMode::Floating,
            ..
        })
    );
    let state = session.state();
    let attached_floating = state
        == EditorSessionState::Attached {
            mode: AttachMode::Floating,
        };
    let single_event = events
        == [EditorSessionEvent::Degraded {
            mode: AttachMode::Floating,
        }];
    let attempts = probe
        .calls
        .iter()
        .map(|c| {
            json!({
                "session":session_id_json(c.id),"size":[c.size.width,c.size.height],
                "mode":format!("{:?}",c.mode),"error":c.refusal.map(|e|format!("{e:?}"))
            })
        })
        .collect::<Vec<_>>();
    Observed {
        valid: same_request && one_retry && degraded && attached_floating && single_event,
        degraded,
        metrics: json!({"attempts":attempts,"same_request":same_request,
            "open_outcome":format!("{outcome:?}"),"state":format!("{state:?}"),
            "degraded_floating":degraded,"attached_floating":attached_floating,
            "degraded_event_only":single_event,"events":events_debug(&events),
            "native_dock_pass":false}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_plugin_host::{PluginEditorSessions, PluginHandle, SessionFailCause};

    fn run(refuse: impl Fn(AttachMode) -> Option<EditorOpError>) -> (Observed, EditorSessionState) {
        let mut sessions = PluginEditorSessions::new();
        let id = sessions.begin_session(PluginHandle::new(1, 1)).unwrap();
        let session = sessions.session_mut(id).unwrap();
        let report = observe(session, |_, _, _, mode| {
            refuse(mode).map_or_else(|| Ok(EditorCapabilities::default()), Err)
        });
        (report, session.state())
    }

    #[test]
    fn only_an_explicit_degrade_satisfies_the_contract() {
        let (report, _) =
            run(|mode| (mode == AttachMode::Docked).then_some(EditorOpError::Unsupported));
        assert!(report.valid && report.degraded);
        assert_eq!(report.metrics["native_dock_pass"], false);
        assert_eq!(report.metrics["attempts"].as_array().unwrap().len(), 2);
        let (advertised, state) = run(|_| None);
        assert!(!advertised.valid && !advertised.degraded);
        assert_eq!(advertised.metrics["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(
            state,
            EditorSessionState::Attached {
                mode: AttachMode::Docked
            }
        );
    }

    #[test]
    fn plugin_error_has_no_fallback_and_fallback_error_is_terminal() {
        let (first, state) = run(|_| Some(EditorOpError::Plugin));
        assert!(!first.valid && !first.degraded);
        assert_eq!(first.metrics["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(
            state,
            EditorSessionState::Failed {
                cause: SessionFailCause::PluginFailed
            }
        );
        let (second, state) = run(|mode| {
            Some(if mode == AttachMode::Docked {
                EditorOpError::Unsupported
            } else {
                EditorOpError::HostLost
            })
        });
        assert!(!second.valid && !second.degraded);
        assert_eq!(second.metrics["attempts"].as_array().unwrap().len(), 2);
        assert_eq!(
            state,
            EditorSessionState::Failed {
                cause: SessionFailCause::HostLost
            }
        );
    }
}
