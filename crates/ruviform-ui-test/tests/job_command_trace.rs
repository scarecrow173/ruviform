use ruviform_ui::{
    DataRegistry, DemoService, ErrorBody, Event, Intent, UiRuntime, WindowId, codes,
};
use ruviform_ui_test::scenario::job::{JobOutcome, JobTraceErrorKind as E, check_job_command};
use serde_json::json;
use std::time::{Duration, Instant};

fn ack() -> Event {
    Event::result_ok("cmd", json!({"job":17,"label":"test"}))
}
fn end() -> Event {
    Event::job_finished(17, json!(null))
}
fn receipt() -> Event {
    Event::result_ok("cmd", json!({"status":"applied","job":17}))
}
fn rejection(code: &str) -> Event {
    Event::result_err("cmd", ErrorBody::new(code, "detail-never-logged"))
}

#[test]
fn checks_whole_batch_with_other_jobs_and_owners() {
    let w = WindowId::new(25);
    let batch = [
        (w, ack()),
        (None, receipt()),
        (w, Event::job_finished(19, json!(3))),
        (w, Event::job_progress(17, 1, 6)),
        (w, end()),
        (w, receipt()),
    ];
    let trace = check_job_command(
        w,
        "cmd",
        batch.iter().map(|(owner, e)| (*owner, e)),
        batch.len(),
    )
    .unwrap();
    assert_eq!(
        (trace.ticket, trace.label, trace.progress_count),
        (17, "test", 1)
    );
    assert!(matches!(trace.outcome,JobOutcome::Finished(data) if data.is_null()));
    let a = ack();
    let b = end();
    assert_eq!(
        check_job_command(None, "cmd", [(None, &a), (w, &b)], 2)
            .unwrap_err()
            .kind,
        E::WrongOwner
    );
    for code in [codes::WORKER_FAILED, codes::SERVICE_ERROR, codes::CANCELLED] {
        let terminal = if code == codes::CANCELLED {
            Event::job_cancelled(17)
        } else {
            Event::job_failed(17, ErrorBody::new(code, "reason"))
        };
        let seq = [ack(), terminal, rejection(code)];
        let trace = check_job_command(
            None,
            "cmd",
            seq[..1].iter().chain(&seq[1..]).map(|e| (None, e)),
            3,
        )
        .unwrap();
        match trace.outcome {
            JobOutcome::Failed(e) => assert_eq!(e.code, code),
            JobOutcome::Cancelled => assert_eq!(code, codes::CANCELLED),
            _ => panic!("failure is not success"),
        }
    }
}

#[test]
fn incomplete_repeated_and_contradictory_streams_fail_closed() {
    for (series, budget, expected, index) in [
        (vec![], 0, E::MissingAck, 0),
        (vec![ack()], 0, E::Limit, 0),
        (vec![end(), ack()], 2, E::InvalidAck, 0),
        (vec![receipt()], 1, E::InvalidAck, 0),
        (
            vec![Event::result_ok("cmd", json!({"job":"17","label":"x"}))],
            1,
            E::InvalidAck,
            0,
        ),
        (
            vec![ack(), Event::job_finished(19, json!(1))],
            2,
            E::MissingTerminal,
            2,
        ),
        (vec![ack(), receipt()], 2, E::OutOfOrder, 1),
        (
            vec![ack(), end(), Event::result_ok("cancel", json!({}))],
            3,
            E::MissingReceipt,
            3,
        ),
        (vec![ack(), end(), end()], 3, E::Duplicate, 2),
        (vec![ack(), end(), receipt(), receipt()], 4, E::Duplicate, 3),
        (
            vec![ack(), end(), receipt(), Event::job_progress(17, 1, 2)],
            4,
            E::Duplicate,
            3,
        ),
        (
            vec![ack(), end(), receipt(), Event::job_progress(100, 1, 2)],
            3,
            E::Limit,
            3,
        ),
        (
            vec![ack(), end(), rejection(codes::CANCELLED)],
            3,
            E::Contradiction,
            2,
        ),
        (
            vec![
                ack(),
                end(),
                Event::result_ok("cmd", json!({"status":"applied","job":18})),
            ],
            3,
            E::Contradiction,
            2,
        ),
        (
            vec![
                ack(),
                Event::job_failed(17, ErrorBody::new(codes::CANCELLED, "x")),
            ],
            2,
            E::InvalidTerminal,
            1,
        ),
        (
            vec![
                ack(),
                Event::job_cancelled(17),
                rejection(codes::WORKER_FAILED),
            ],
            3,
            E::Contradiction,
            2,
        ),
    ] {
        let err =
            check_job_command(None, "cmd", series.iter().map(|e| (None, e)), budget).unwrap_err();
        assert_eq!((err.kind, err.index), (expected, index));
        assert!(!format!("{err:?}").contains("detail-never-logged"));
    }
}

#[test]
fn actual_dispatch_and_routed_drain_are_borrowed_without_stealing_events() {
    let mut rt = UiRuntime::new(DataRegistry::new());
    rt.register_service(DemoService::new()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut raw = rt.dispatch_op("cmd", "demo.sleep", json!({"ms":1}));
    while rt.has_running_jobs() {
        assert!(Instant::now() < deadline && raw.len() < 128);
        raw.extend(rt.poll(Some(Duration::from_millis(10))));
    }
    let trace = check_job_command(None, "cmd", raw.iter().map(|e| (None, e)), 128).unwrap();
    assert!(matches!(trace.outcome, JobOutcome::Finished(_)));
    let win = WindowId::new(24).unwrap();
    let mut routed =
        rt.dispatch_window_intent(win, Intent::new("cmd", "demo.sleep", json!({"ms":1})));
    while rt.has_running_jobs() {
        assert!(Instant::now() < deadline && routed.len() < 128);
        routed.extend(rt.drain_jobs_routed());
        std::thread::yield_now();
    }
    let observed = check_job_command(
        Some(win),
        "cmd",
        routed.iter().map(|r| (r.window, &r.event)),
        128,
    )
    .unwrap();
    assert!(matches!(observed.outcome, JobOutcome::Finished(_)));
    assert_ne!(trace.ticket, observed.ticket);
    assert!(matches!(&raw[0], Event::Result { ok: true, .. }));
}

#[test]
fn history_cursor_rejects_loss_and_skips_already_read_events() {
    fn take_new(
        history: &[Event],
        cursor: &mut usize,
        truncated: bool,
    ) -> Option<std::ops::Range<usize>> {
        if truncated || *cursor > history.len() {
            return None;
        }
        let added = *cursor..history.len();
        *cursor = history.len();
        Some(added)
    }
    let history = [
        receipt(),
        ack(),
        Event::result_ok("other", json!({"job":19,"label":"b"})),
        Event::job_progress(19, 1, 2),
        Event::job_finished(19, json!(3)),
        Event::result_ok("other", json!({"status":"applied","job":19})),
        end(),
        receipt(),
    ];
    let mut cursor = 1;
    let a = take_new(&history[..3], &mut cursor, false).unwrap();
    assert!(
        take_new(&history[..3], &mut cursor, false)
            .unwrap()
            .is_empty()
    );
    let b = take_new(&history, &mut cursor, false).unwrap();
    let events = history[a].iter().chain(&history[b]).map(|e| (None, e));
    let trace = check_job_command(None, "cmd", events, history.len() - 1).unwrap();
    assert_eq!((trace.ticket, trace.progress_count), (17, 0));
    assert!(take_new(&history[..2], &mut cursor, false).is_none());
    assert!(take_new(&history, &mut cursor, true).is_none());
}
