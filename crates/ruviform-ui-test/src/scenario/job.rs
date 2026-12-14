//! Borrowed, bounded verification of one job command dispatched by one UI runtime.
//! Record each complete dispatch/poll batch exactly once, including the final
//! receipt. The caller owns any history cursor, deadline and collection bound;
//! do not feed a truncated stream or reuse a command ID within that interval.

use ruviform_ui::{ErrorBody, Event, JobState, WindowId, codes};
use serde_json::Value;

/// A matching ACK, terminal and receipt. Only Finished means the job succeeded.
#[derive(Debug)]
pub struct JobTrace<'a> {
    /// The ACK's job number.
    pub ticket: u64,
    /// The runtime-supplied label.
    pub label: &'a str,
    /// Number of progress reports observed, not units processed.
    pub progress_count: usize,
    /// Borrowed terminal, without product-specific interpretation.
    pub outcome: JobOutcome<'a>,
}

/// A validated terminal event.
#[non_exhaustive]
#[derive(Debug, Clone, Copy)]
pub enum JobOutcome<'a> {
    /// Successful payload, possibly JSON null.
    Finished(&'a Value),
    /// Worker or service failure.
    Failed(&'a ErrorBody),
    /// The job, not merely the cancel command, was cancelled.
    Cancelled,
}

/// Error classes, intentionally free of message contents.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobTraceErrorKind {
    /// The stream did not start.
    MissingAck,
    /// First event was not the expected job acknowledgement.
    InvalidAck,
    /// No terminal for the acknowledged job.
    MissingTerminal,
    /// A terminal without a matching receipt.
    MissingReceipt,
    /// The same ticket appeared in another window.
    WrongOwner,
    /// A matching receipt arrived before the terminal.
    OutOfOrder,
    /// Malformed or unknown job state.
    InvalidTerminal,
    /// Receipt and terminal disagree.
    Contradiction,
    /// Duplicate completion or activity after the terminal.
    Duplicate,
    /// History exceeded the caller's maximum.
    Limit,
}

/// Redacted error; index is zero-based, or the event count at EOF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobTraceError {
    /// Failure category.
    pub kind: JobTraceErrorKind,
    /// Position in the supplied stream.
    pub index: usize,
    /// Known only after validating the acknowledgement.
    pub ticket: Option<u64>,
}

fn matches_receipt(
    outcome: JobOutcome<'_>,
    ticket: u64,
    ok: bool,
    data: Option<&Value>,
    error: Option<&ErrorBody>,
) -> bool {
    match outcome {
        JobOutcome::Finished(_) => {
            ok && error.is_none()
                && data
                    .is_some_and(|d| d["status"] == "applied" && d["job"].as_u64() == Some(ticket))
        }
        JobOutcome::Failed(e) => {
            !ok && data.is_none() && error.is_some_and(|err| err.code == e.code)
        }
        JobOutcome::Cancelled => {
            !ok && data.is_none() && error.is_some_and(|e| e.code == codes::CANCELLED)
        }
    }
}

/// Validate an already observed finite sequence. Ownerless is not a wildcard.
/// Scans once, including unrelated events and everything after the receipt.
/// No polling, sleeping or mutation of the source. Non-RT, constant space.
///
/// # Errors
/// The earliest ordering, shape, identity or budget violation, without payloads.
pub fn check_job_command<'a>(
    owner: Option<WindowId>,
    command_id: &str,
    events: impl IntoIterator<Item = (Option<WindowId>, &'a Event)>,
    max_events: usize,
) -> Result<JobTrace<'a>, JobTraceError> {
    use JobTraceErrorKind as E;
    let mut iter = events.into_iter();
    let before = |kind| JobTraceError {
        kind,
        index: 0,
        ticket: None,
    };
    let first = iter.next().ok_or_else(|| before(E::MissingAck))?;
    if max_events == 0 {
        return Err(before(E::Limit));
    }
    let (ticket, label) = parse_ack(owner, command_id, first)?;
    let err = |kind, index| JobTraceError {
        kind,
        index,
        ticket: Some(ticket),
    };
    let mut count = 1;
    let mut progress_count = 0;
    let mut done = None;
    let mut receipt = false;
    for (win, event) in iter {
        let index = count;
        if index == max_events {
            return Err(err(E::Limit, index));
        }
        count += 1;
        match event {
            Event::Job {
                job,
                state,
                data,
                error,
                done: units,
                total,
                detail,
            } if *job == ticket => {
                if win != owner {
                    return Err(err(E::WrongOwner, index));
                }
                if done.is_some() {
                    return Err(err(E::Duplicate, index));
                }
                if *state == JobState::Progress
                    && units.is_some()
                    && total.is_some()
                    && data.is_none()
                    && error.is_none()
                {
                    progress_count += 1;
                    continue;
                }
                if units.is_some() || total.is_some() || detail.is_some() {
                    return Err(err(E::InvalidTerminal, index));
                }
                done = Some(match (state, data, error) {
                    (JobState::Finished, Some(v), None) => JobOutcome::Finished(v),
                    (JobState::Failed, None, Some(e)) if !e.is_cancelled() => JobOutcome::Failed(e),
                    (JobState::Cancelled, None, None) => JobOutcome::Cancelled,
                    _ => return Err(err(E::InvalidTerminal, index)),
                });
            }
            Event::Result {
                id,
                ok,
                data,
                error,
            } if win == owner && id == command_id => {
                let outcome = done.ok_or_else(|| err(E::OutOfOrder, index))?;
                if receipt {
                    return Err(err(E::Duplicate, index));
                }
                if !matches_receipt(outcome, ticket, *ok, data.as_ref(), error.as_ref()) {
                    return Err(err(E::Contradiction, index));
                }
                receipt = true;
            }
            _ => {}
        }
    }
    let outcome = done.ok_or_else(|| err(E::MissingTerminal, count))?;
    if !receipt {
        return Err(err(E::MissingReceipt, count));
    }
    Ok(JobTrace {
        ticket,
        label,
        progress_count,
        outcome,
    })
}

fn parse_ack<'a>(
    owner: Option<WindowId>,
    command_id: &str,
    first: (Option<WindowId>, &'a Event),
) -> Result<(u64, &'a str), JobTraceError> {
    let (
        w,
        Event::Result {
            id,
            ok: true,
            data: Some(d),
            error: None,
        },
    ) = first
    else {
        return Err(JobTraceError {
            kind: JobTraceErrorKind::InvalidAck,
            index: 0,
            ticket: None,
        });
    };
    if w != owner || id != command_id || d.get("status").is_some() {
        return Err(JobTraceError {
            kind: JobTraceErrorKind::InvalidAck,
            index: 0,
            ticket: None,
        });
    }
    let (Some(ticket), Some(label)) = (d["job"].as_u64(), d["label"].as_str()) else {
        return Err(JobTraceError {
            kind: JobTraceErrorKind::InvalidAck,
            index: 0,
            ticket: None,
        });
    };
    Ok((ticket, label))
}
