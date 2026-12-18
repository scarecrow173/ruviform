//! B3 test harness: distinguish an observed UI-only pause from process loss.
//! This is evidence about the specified window's dispatcher, not pixels,
//! native user input, or production isolation on a different run.

use serde_json::{Value, json};

const SCHEMA: &str = "rf1726-b0-observer/v1";
// dispatch_probe uses this stable prefix plus GetLastError's numeric value.
// Access denied, unknown failures and a vanished HWND are not a live timeout.
const TIMED_OUT: &str = "SendMessageTimeoutW: win32 error 1460";

fn start_matches(row: &Value, root: u64, editor: u64, child: u32) -> bool {
    root != 0
        && editor != 0
        && root != editor
        && child != 0
        && row["schema"] == SCHEMA
        && row["event"] == "start"
        && row["root"].as_u64() == Some(root)
        && row["editor"].as_u64() == Some(editor)
        && row["child_pid"].as_u64() == Some(u64::from(child))
}

fn responded(window: &Value) -> bool {
    window.get("probe_error").is_some_and(Value::is_null)
        && window["alive"].as_bool() == Some(true)
        && window["probe_ms"]
            .as_f64()
            .is_some_and(|ms| ms.is_finite() && ms >= 0.0)
}

fn live_identity(row: &Value, child: u32) -> bool {
    row["editor_owner_pid"].as_u64() == Some(u64::from(child))
        && row["child_pid_alive"].as_bool() == Some(true)
        && row["editor"]["alive"].as_bool() == Some(true)
}

/// For the live, potentially still-open file, require a fresh first sample
/// from the exact observer before triggering the fixture.
pub(crate) fn baseline_ready(
    raw: &str,
    root: u64,
    editor: u64,
    child: u32,
    not_before: u64,
) -> bool {
    let mut rows = raw.lines().map(serde_json::from_str::<Value>);
    let Some(Ok(start)) = rows.next() else {
        return false;
    };
    start_matches(&start, root, editor, child)
        && start["recorded_unix_ms"]
            .as_u64()
            .is_some_and(|t| t >= not_before)
        && rows.any(|r| {
            r.is_ok_and(|v| {
                v["event"] == "sample"
                    && v["schema"] == SCHEMA
                    && live_identity(&v, child)
                    && responded(&v["editor"])
                    && responded(&v["root"])
            })
        })
}

/// Poll only the freshly written independent journal; the final, complete
/// journal and both interval boundaries are still required for a verdict.
pub(crate) fn saw_timeout(raw: &str, child: u32, after: u64) -> bool {
    raw.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|row| {
            row["schema"] == SCHEMA
                && row["event"] == "sample"
                && live_identity(&row, child)
                && row["sample_started_unix_ms"]
                    .as_u64()
                    .is_some_and(|t| t > after)
                && responded(&row["root"])
                && row["editor"]["probe_error"].as_str() == Some(TIMED_OUT)
        })
}

pub(crate) fn brackets_action(phase: &Value, begin: u64, end: u64) -> bool {
    // Only consecutive timeout observations may witness the *same* pause.
    // Any editor reply or inconclusive live probe separates the runs.
    begin <= end
        && phase["timeout_runs"].as_array().is_some_and(|runs| {
            runs.iter().any(|run| {
                run["first_timeout_end"].as_u64().is_some_and(|t| t < begin)
                    && run["last_timeout_begin"].as_u64().is_some_and(|t| t > end)
            })
        })
}

/// Samples overlapping either boundary cannot establish the fault. Missing,
/// stale, truncated, malformed, mismatched or post-mortem evidence fails closed.
pub(crate) fn editor_phase(
    raw: &str,
    root: u64,
    editor: u64,
    child: u32,
    trigger: u64,
    detection: u64,
) -> Result<Value, &'static str> {
    if trigger >= detection {
        return Err("empty or reversed detection interval");
    }
    let mut rows = raw.lines().map(serde_json::from_str::<Value>);
    let start = rows
        .next()
        .ok_or("missing observer header")?
        .map_err(|_| "malformed observer header")?;
    if !start_matches(&start, root, editor, child) {
        return Err("wrong observer identity");
    }
    let mut previous = start["recorded_unix_ms"]
        .as_u64()
        .ok_or("missing start time")?;
    let mut ended = false;
    let mut baseline = 0_u32;
    let mut live_timeouts = 0_u32;
    let mut timeout_runs = Vec::new();
    let mut current_run: Option<(u64, u64)> = None;
    for parsed in rows {
        let row = parsed.map_err(|_| "malformed observer row")?;
        let end = row["t_unix_ms"]
            .as_u64()
            .ok_or("missing observation time")?;
        if ended || row["schema"] != SCHEMA || end < previous {
            return Err("out of order or wrong schema");
        }
        match row["event"].as_str() {
            Some("end") => {
                ended = true;
            }
            Some("sample") => {
                let begin = row["sample_started_unix_ms"]
                    .as_u64()
                    .ok_or("missing sample start")?;
                if begin < previous || begin > end {
                    return Err("invalid sample boundaries");
                }
                if !responded(&row["root"]) {
                    return Err("independent host dispatcher not responsive");
                }
                if end < trigger && live_identity(&row, child) && responded(&row["editor"]) {
                    baseline += 1;
                }
                if begin > trigger && end < detection {
                    if !live_identity(&row, child) {
                        return Err("editor identity or live process lost within interval");
                    }
                    if row["editor"]["probe_error"].as_str() == Some(TIMED_OUT)
                        && row["editor"].get("probe_ms").is_some_and(Value::is_null)
                    {
                        live_timeouts += 1;
                        current_run.get_or_insert((end, begin)).1 = begin;
                    } else if let Some(run) = current_run.take() {
                        timeout_runs.push(run);
                    }
                }
            }
            _ => return Err("unexpected observer event"),
        }
        previous = end;
    }
    if !ended || previous < detection {
        return Err("incomplete observer journal");
    }
    if baseline == 0 || live_timeouts == 0 {
        return Err("no healthy control or no live editor timeout inside the fault interval");
    }
    timeout_runs.extend(current_run);
    let runs: Vec<_> = timeout_runs
        .iter()
        .map(|(first, last)| json!({"first_timeout_end":first, "last_timeout_begin":last}))
        .collect();
    Ok(
        json!({"healthy_pre_trigger_samples":baseline, "live_editor_timeout_samples":live_timeouts,
              "first_timeout_end":timeout_runs.first().map(|run| run.0),
              "last_timeout_begin":timeout_runs.last().map(|run| run.1), "timeout_runs":runs,
              "trigger_unix_ms":trigger, "detection_unix_ms":detection, "child_pid":child}),
    )
}

pub(crate) fn restriction_order(detection: &Value) -> &'static str {
    let restricted = detection["stopped_on_restricted"].as_bool() == Some(true)
        && detection["gate"].as_str() == Some("Restricted")
        && detection["stopped_on_terminal"].as_bool() != Some(true);
    let attributed = detection["events"].as_array().is_some_and(|events| {
        events.iter().any(|event| {
            event["kind"].as_str() == Some("TerminationRequested")
                && event["fault"].as_str() == Some("PluginUi")
        })
    });
    if restricted && attributed {
        "restricted_before_terminal"
    } else if detection["stopped_on_terminal"].as_bool() == Some(true) {
        "terminal_before_restriction"
    } else if restricted {
        "restricted_without_plugin_ui_attribution"
    } else {
        "no_restriction_observed"
    }
}

fn first_event_index(events: &[Value], kind: &str) -> Option<usize> {
    events
        .iter()
        .position(|event| event["kind"].as_str() == Some(kind))
}

pub(crate) fn terminal_recovery(events: &[Value]) -> Value {
    let restart = first_event_index(events, "Restarted");
    let before_restart = |kind: &str| {
        first_event_index(events, kind)
            .filter(|index| restart.is_none_or(|restart| *index < restart))
    };
    let requested = before_restart("TerminationRequested");
    let forced = before_restart("ForcedTerminationRequested");
    let confirmed = before_restart("TerminationConfirmed");
    let recovery_failed = first_event_index(events, "RecoveryFailed").is_some()
        || first_event_index(events, "GaveUp").is_some();
    let path = match (restart, confirmed, requested, forced, recovery_failed) {
        (Some(_), Some(_), _, _, _) => "monitor_termination_confirmed",
        (Some(_), None, Some(_), _, _) | (Some(_), None, None, Some(_), _) => {
            "death_notification_after_monitor_restriction"
        }
        (Some(_), None, None, None, _) => "death_notification_without_monitor_restriction",
        (None, _, _, _, true) => "recovery_failed",
        (None, _, _, _, false) => "no_recovery",
    };
    json!({
        "path": path,
        "restart_observed": restart.is_some(),
        "termination_requested_before_restart": requested.is_some(),
        "forced_termination_requested_before_restart": forced.is_some(),
        "termination_confirmed_before_restart": confirmed.is_some(),
        "termination_method": confirmed.map(|index| events[index]["method"].clone()),
        "process_death_confirmed": confirmed.map(|index| events[index]["process_death_confirmed"].clone()),
        "death_notification_inferred": restart.is_some() && confirmed.is_none(),
        "death_notification_inference": "the supervision ledger has no explicit host notification event; a restart without a prior TerminationConfirmed can only have recovered through that notification path in this lane",
        "event_order": events.iter().filter_map(|event| event["kind"].as_str()).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal() -> Vec<Value> {
        let response = json!({"alive":true,"probe_ms":2,"probe_error":null});
        let sample = |a: u64, b: u64, editor: Value| {
            json!({"schema":SCHEMA, "event":"sample",
            "sample_started_unix_ms":a,"t_unix_ms":b,"child_pid_alive":true,"editor_owner_pid":7,
            "root":response,"editor":editor})
        };
        vec![
            json!({"schema":SCHEMA,"event":"start","root":5,"editor":6,"child_pid":7,"recorded_unix_ms":1}),
            sample(2, 3, response.clone()),
            sample(
                12,
                14,
                json!({"alive":true,"probe_ms":null,"probe_error":TIMED_OUT}),
            ),
            json!({"schema":SCHEMA,"event":"end","t_unix_ms":25}),
        ]
    }

    fn lines(rows: &[Value]) -> String {
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn accepts_only_the_same_live_target_with_a_healthy_control_and_a_live_timeout() {
        let rows = journal();
        let raw = lines(&rows);
        assert!(baseline_ready(&raw, 5, 6, 7, 1));
        assert!(!baseline_ready(&raw, 5, 6, 7, 2));
        assert!(editor_phase(&raw, 5, 6, 7, 10, 21).is_ok());
        assert!(editor_phase(&raw, 5, 6, 8, 10, 21).is_err());
        assert!(editor_phase(&raw, 5, 6, 7, 13, 21).is_err()); // overlaps submission
        assert!(editor_phase(&raw, 5, 6, 7, 10, 13).is_err()); // straddles detection
        assert!(editor_phase(&lines(&rows[..3]), 5, 6, 7, 10, 21).is_err());
    }

    #[test]
    fn message_loop_and_action_must_be_proven_separately_in_the_same_pause() {
        let mut rows = journal();
        let mut later = rows[2].clone();
        later["sample_started_unix_ms"] = json!(18);
        later["t_unix_ms"] = json!(19);
        rows.insert(3, later);
        let raw = lines(&rows);
        assert!(saw_timeout(&raw, 7, 10));
        assert!(!saw_timeout(&raw, 8, 10));
        let p = editor_phase(&raw, 5, 6, 7, 10, 21).unwrap();
        assert!(brackets_action(&p, 15, 17));
        assert!(!brackets_action(&p, 13, 17));
        assert!(!brackets_action(&p, 15, 18));
        assert!(!brackets_action(&p, 17, 15));
    }

    fn retime(row: &Value, begin: u64, end: u64) -> Value {
        let mut row = row.clone();
        row["sample_started_unix_ms"] = json!(begin);
        row["t_unix_ms"] = json!(end);
        row
    }

    #[test]
    fn interrupted_timeouts_cannot_bracket_a_host_action() {
        let base = journal();
        for editor in [
            base[1]["editor"].clone(), // observed recovery
            json!({"alive":true,"probe_error":"access denied","probe_ms":null}),
            json!({"alive":true}), // liveness alone is not a dispatcher timeout
            json!({"alive":true,"probe_error":TIMED_OUT,"probe_ms":2}),
        ] {
            let mut rows = base.clone();
            let mut interruption = retime(&rows[2], 15, 16);
            interruption["editor"] = editor;
            rows.splice(3..3, [interruption, retime(&base[2], 18, 19)]);
            let proof = editor_phase(&lines(&rows), 5, 6, 7, 10, 21).unwrap();
            assert_eq!(proof["live_editor_timeout_samples"], 2);
            assert!(!brackets_action(&proof, 15, 17));
        }
    }

    #[test]
    fn a_recovery_separates_two_independently_bracketed_actions() {
        let mut rows = journal();
        let timeout = rows[2].clone();
        let recovery = rows[1].clone();
        rows[3]["t_unix_ms"] = json!(50);
        rows.splice(
            3..3,
            [
                retime(&timeout, 18, 19),
                retime(&recovery, 20, 21),
                retime(&timeout, 23, 24),
                retime(&timeout, 29, 30),
            ],
        );
        let proof = editor_phase(&lines(&rows), 5, 6, 7, 10, 40).unwrap();
        assert!(brackets_action(&proof, 15, 17));
        assert!(brackets_action(&proof, 25, 28));
        assert!(!brackets_action(&proof, 17, 23));
        assert!(!brackets_action(&proof, 19, 22));
        assert!(!brackets_action(&proof, 24, 28)); // touches rather than follows the timeout
        assert!(!brackets_action(&proof, 25, 29)); // touches rather than precedes the timeout
    }

    #[test]
    fn dead_wrong_owner_host_failure_and_non_timeout_cannot_pass() {
        for (pointer, replacement) in [
            ("/child_pid_alive", json!(false)),
            ("/editor/alive", json!(false)),
            ("/editor_owner_pid", json!(9)),
            ("/editor/probe_error", json!("access denied")),
            ("/root/probe_error", json!(TIMED_OUT)),
            ("/sample_started_unix_ms", json!(1)),
        ] {
            let mut rows = journal();
            *rows[2].pointer_mut(pointer).unwrap() = replacement;
            assert!(editor_phase(&lines(&rows), 5, 6, 7, 10, 21).is_err());
        }
    }

    #[test]
    fn restriction_order_requires_restriction_attribution_and_no_terminal_stop() {
        let mut detection = json!({
            "gate": "Restricted",
            "stopped_on_restricted": true,
            "stopped_on_terminal": false,
            "events": [{"kind":"TerminationRequested","fault":"PluginUi"}],
        });
        assert_eq!(restriction_order(&detection), "restricted_before_terminal");
        detection["events"] = json!([{"kind":"TerminationRequested","fault":"PluginProcess"}]);
        assert_eq!(
            restriction_order(&detection),
            "restricted_without_plugin_ui_attribution"
        );
        detection["events"] = json!([{"kind":"TerminationRequested","fault":"PluginUi"}]);
        detection["stopped_on_terminal"] = json!(true);
        assert_eq!(restriction_order(&detection), "terminal_before_restriction");
        detection["stopped_on_restricted"] = json!(false);
        detection["stopped_on_terminal"] = json!(false);
        assert_eq!(restriction_order(&detection), "no_restriction_observed");
    }

    #[test]
    fn terminal_recovery_separates_monitor_termination_from_death_notification() {
        let requested = json!({"kind":"TerminationRequested"});
        let confirmed = json!({"kind":"TerminationConfirmed","method":"GracefulDestroy","process_death_confirmed":true});
        let forced = json!({"kind":"ForcedTerminationRequested"});
        let restarted = json!({"kind":"Restarted"});

        let monitor = terminal_recovery(&[requested.clone(), confirmed.clone(), restarted.clone()]);
        assert_eq!(monitor["path"], "monitor_termination_confirmed");
        assert_eq!(monitor["termination_method"], "GracefulDestroy");
        assert_eq!(monitor["death_notification_inferred"], false);

        let after_restriction = terminal_recovery(&[requested.clone(), restarted.clone()]);
        assert_eq!(
            after_restriction["path"],
            "death_notification_after_monitor_restriction"
        );
        assert_eq!(after_restriction["death_notification_inferred"], true);

        let after_forced = terminal_recovery(&[forced, restarted.clone()]);
        assert_eq!(
            after_forced["path"],
            "death_notification_after_monitor_restriction"
        );

        let without_restriction = terminal_recovery(&[restarted]);
        assert_eq!(
            without_restriction["path"],
            "death_notification_without_monitor_restriction"
        );

        let failed = terminal_recovery(&[requested, json!({"kind":"RecoveryFailed"})]);
        assert_eq!(failed["path"], "recovery_failed");
        assert_eq!(terminal_recovery(&[])["path"], "no_recovery");
    }
}
