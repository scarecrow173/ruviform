//! Pure classifier for the RF1732 outside-drag capture-measurement
//! interval. Everything here is a pure function over a normalized
//! event trace — no I/O, no Win32 — so every verdict branch is
//! reproducible in table-driven unit tests before any real window
//! runs. The judgment chain is `AwaitSet → Held → Moved → Up →
//! Released`; the proof of capture-blindness is only one specific
//! terminal shape (complete interval, zero raw move/up deliveries, no
//! mid-sequence loss, editor still owning capture at the end marker).

/// One normalized event inside the capture-test interval, in journal
/// order. Noise messages (focus, activate, and other recorded traffic
/// that is not part of the drag protocol) never reach this type — the
/// interval validator drops them while building the trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragEvent {
    /// The fixture processed the start marker on the editor thread;
    /// `owner` is its `GetCapture` observation at that moment.
    Start { owner: u64 },
    /// The fixture performed `SetCapture` after the button went down;
    /// `owner` is its post-set `GetCapture` observation.
    CaptureSet { owner: u64 },
    /// The fixture performed `ReleaseCapture`.
    CaptureRelease,
    /// `WM_CAPTURECHANGED` arrived at the editor.
    CaptureChanged,
    /// `WM_MOUSEMOVE` in editor client coordinates; `owner` is the
    /// dispatch-time capture owner, `lbutton` the `MK_LBUTTON` bit.
    MouseMove {
        x: i32,
        y: i32,
        owner: u64,
        lbutton: bool,
    },
    /// `WM_LBUTTONDOWN` in editor client coordinates.
    ButtonDown { x: i32, y: i32, owner: u64 },
    /// `WM_LBUTTONUP` in editor client coordinates.
    ButtonUp {
        x: i32,
        y: i32,
        owner: u64,
        lbutton: bool,
    },
    /// The fixture processed the end marker on the editor thread;
    /// `owner` is its `GetCapture` observation at that moment.
    End { owner: u64 },
}

/// The four verdicts the measurement can reach. `FailCaptureBlind` is
/// the only one that proves the wire delivery path is capture-blind;
/// `FailDelivery` is a measured wire defect that is *not* capture
/// blindness (something arrived, but wrong); `Inconclusive` means the
/// measurement itself was invalid and says nothing about the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragVerdict {
    Pass,
    FailCaptureBlind,
    FailDelivery,
    Inconclusive,
}

/// The classifier output: verdict plus a machine-readable reason, the
/// raw move/up counts (taken before any validity filtering), and the
/// end-marker capture owner for the evidence record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DragClassification {
    pub verdict: DragVerdict,
    pub reason: &'static str,
    pub raw_moves: usize,
    pub raw_ups: usize,
    pub end_owner: u64,
}

/// The scan-pass findings over one trace: positions, counts, and
/// anomaly flags the decision tree evaluates. Kept separate from the
/// verdict logic so each half stays small enough to read in one
/// sitting.
/// Where the capture-establishment step stands: the chain starts in
/// `AwaitSet` and a set is only meaningful when the editor itself owns
/// it.
#[derive(Default, PartialEq)]
enum SetState {
    #[default]
    Awaiting,
    EditorOwned,
    WrongOwner,
}

#[derive(Default)]
struct Scan {
    set_state: SetState,
    reacquired: bool,
    first_move_pos: Option<usize>,
    first_up_pos: Option<usize>,
    valid_move_pos: Option<usize>,
    valid_up_pos: Option<usize>,
    valid_moves: usize,
    valid_ups: usize,
    invalid_move: Option<&'static str>,
    invalid_up: Option<&'static str>,
    loss_before_up: bool,
    release_after_up: bool,
}

/// Single pass over the trace in journal order — the judgment chain
/// `AwaitSet → Held → Moved → Up → Released` — collecting the facts
/// the decision tree needs. Validity is per-record: editor-owned,
/// signed-coordinate match against the outside point, `MK_LBUTTON`
/// held for the move and released for the up.
fn scan_drag_trace(trace: &[DragEvent], editor: u64, outside: (i32, i32), tolerance: i32) -> Scan {
    let near =
        |x: i32, y: i32| (x - outside.0).abs() <= tolerance && (y - outside.1).abs() <= tolerance;
    let mut scan = Scan::default();
    let mut phase = 0_u8; // 0 AwaitSet, 1 Held, 2 Moved, 3 Up
    let mut up_seen = false;
    for (index, event) in trace.iter().enumerate() {
        match *event {
            DragEvent::Start { .. } | DragEvent::End { .. } | DragEvent::ButtonDown { .. } => {}
            DragEvent::CaptureSet { owner } => {
                if scan.set_state != SetState::Awaiting {
                    // Any second SetCapture — with or without an
                    // observed loss — is re-acquisition and can never
                    // evidence an unbroken hold.
                    scan.reacquired = true;
                } else if owner == editor {
                    scan.set_state = SetState::EditorOwned;
                    if phase == 0 {
                        phase = 1;
                    }
                } else {
                    scan.set_state = SetState::WrongOwner;
                }
            }
            DragEvent::MouseMove {
                x,
                y,
                owner,
                lbutton,
            } => {
                if scan.first_move_pos.is_none() {
                    scan.first_move_pos = Some(index);
                }
                let valid = owner == editor && lbutton && near(x, y);
                if valid {
                    scan.valid_moves += 1;
                    if scan.valid_move_pos.is_none() {
                        scan.valid_move_pos = Some(index);
                    }
                    if phase == 1 {
                        phase = 2;
                    }
                } else if scan.invalid_move.is_none() {
                    scan.invalid_move = Some(if owner != editor {
                        "move-owner-mismatch"
                    } else if !lbutton {
                        "move-button-state-invalid"
                    } else {
                        "move-coordinate-mismatch"
                    });
                }
            }
            DragEvent::ButtonUp {
                x,
                y,
                owner,
                lbutton,
            } => {
                up_seen = true;
                if scan.first_up_pos.is_none() {
                    scan.first_up_pos = Some(index);
                }
                let valid = owner == editor && !lbutton && near(x, y);
                if valid {
                    scan.valid_ups += 1;
                    if scan.valid_up_pos.is_none() {
                        scan.valid_up_pos = Some(index);
                    }
                    if phase == 2 {
                        phase = 3;
                    }
                } else if scan.invalid_up.is_none() {
                    scan.invalid_up = Some(if owner != editor {
                        "up-owner-mismatch"
                    } else if lbutton {
                        "up-button-state-invalid"
                    } else {
                        "up-coordinate-mismatch"
                    });
                }
            }
            DragEvent::CaptureRelease | DragEvent::CaptureChanged => {
                if up_seen {
                    // Any release/capture-changed after an up — valid
                    // or not — is the fixture's response to that up.
                    // The pair after a valid up collapses into one
                    // release here, and a release right after an
                    // invalid up never reclassifies as a loss.
                    scan.release_after_up = true;
                } else {
                    scan.loss_before_up = true;
                }
            }
        }
    }
    scan
}

/// Classifies one capture-test trace against the judgment chain.
///
/// * `editor` — the editor HWND the capture must belong to.
/// * `outside` — the outside point in signed editor client
///   coordinates; valid deliveries must land within `tolerance`.
///
/// Branch contract (pinned by the table-driven tests below):
///
/// * Pass requires the normal order — editor-owned set, valid move,
///   valid up — plus release confirmation; the `WM_CAPTURECHANGED` +
///   release pair after a valid up is one release, not two events.
/// * `FailCaptureBlind` requires zero raw moves *and* zero raw ups in
///   the complete interval, no mid-sequence loss, and the editor still
///   owning capture at the end marker.
/// * Order reversal, duplicates, coordinate/button/owner-invalid
///   deliveries, and one-sided delivery are `FailDelivery` — never a
///   capture-blindness proof. A release right after an invalid up is
///   the fixture's correct response to that up and must not reclassify
///   the outcome as inconclusive.
/// * Early loss (release/capture-changed before any up), capture
///   re-acquisition, a missing or foreign-owned set, a missing release
///   after a valid up, and a non-editor end owner on the non-delivery
///   path are `Inconclusive`.
pub(crate) fn classify_drag(
    trace: &[DragEvent],
    editor: u64,
    outside: (i32, i32),
    tolerance: i32,
) -> DragClassification {
    // Raw counts before any validity filtering — the proof cares about
    // whether *anything* arrived, not whether it arrived correctly.
    let raw_moves = trace
        .iter()
        .filter(|e| matches!(e, DragEvent::MouseMove { .. }))
        .count();
    let raw_ups = trace
        .iter()
        .filter(|e| matches!(e, DragEvent::ButtonUp { .. }))
        .count();
    let end_owner = trace
        .iter()
        .rev()
        .find_map(|e| match e {
            DragEvent::End { owner } => Some(*owner),
            _ => None,
        })
        .unwrap_or(0);
    let classification = |verdict, reason| DragClassification {
        verdict,
        reason,
        raw_moves,
        raw_ups,
        end_owner,
    };

    let scan = scan_drag_trace(trace, editor, outside, tolerance);

    // Inconclusive structural conditions first — except that a measured
    // delivery defect is decisive evidence about the wire and outranks
    // a later loss, so delivery failures are evaluated before the
    // early-loss inconclusive below.
    if scan.set_state == SetState::Awaiting {
        return classification(DragVerdict::Inconclusive, "set-unconfirmed");
    }
    if scan.set_state == SetState::WrongOwner {
        return classification(DragVerdict::Inconclusive, "set-not-editor-owned");
    }
    if scan.reacquired {
        return classification(DragVerdict::Inconclusive, "capture-reacquired");
    }

    // Delivery defects: reversal, duplicates, invalid records, partial
    // delivery — all FailDelivery, none a capture-blindness proof.
    if let (Some(mv), Some(up)) = (scan.first_move_pos, scan.first_up_pos)
        && up < mv
    {
        return classification(DragVerdict::FailDelivery, "order-reversed");
    }
    if scan.valid_moves > 1 || scan.valid_ups > 1 {
        return classification(DragVerdict::FailDelivery, "duplicate-delivery");
    }
    if let Some(reason) = scan.invalid_move {
        return classification(DragVerdict::FailDelivery, reason);
    }
    if let Some(reason) = scan.invalid_up {
        return classification(DragVerdict::FailDelivery, reason);
    }
    match (scan.valid_move_pos, scan.valid_up_pos) {
        (Some(_), None) if raw_ups == 0 => {
            return classification(DragVerdict::FailDelivery, "partial-delivery");
        }
        (None, Some(_)) if raw_moves == 0 => {
            return classification(DragVerdict::FailDelivery, "partial-delivery");
        }
        _ => {}
    }

    if scan.loss_before_up {
        return classification(DragVerdict::Inconclusive, "capture-lost-early");
    }

    match (scan.valid_move_pos, scan.valid_up_pos) {
        (Some(_), Some(_)) => {
            if scan.release_after_up {
                classification(DragVerdict::Pass, "drag-continued-and-released")
            } else {
                classification(DragVerdict::Inconclusive, "release-unconfirmed")
            }
        }
        (None, None) if raw_moves == 0 && raw_ups == 0 => {
            if end_owner == editor {
                classification(DragVerdict::FailCaptureBlind, "capture-blind-proven")
            } else {
                classification(DragVerdict::Inconclusive, "end-owner-mismatch")
            }
        }
        // Anything else — a valid move paired with a raw-but-invalid
        // up is already caught above; mixed leftovers are delivery
        // defects rather than proofs.
        _ => classification(DragVerdict::FailDelivery, "partial-delivery"),
    }
}

/// Interval integrity failure — every one of these makes the
/// measurement `Inconclusive` before the state machine even runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntervalFault {
    StartUnconfirmed,
    EndUnconfirmed,
    JournalGap,
    JournalCorrupt,
    ForeignRecord,
    JournalWriteFault,
}

impl IntervalFault {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::StartUnconfirmed => "start-unconfirmed",
            Self::EndUnconfirmed => "end-unconfirmed",
            Self::JournalGap => "journal-gap",
            Self::JournalCorrupt => "journal-corrupt",
            Self::ForeignRecord => "foreign-record",
            Self::JournalWriteFault => "journal-fault",
        }
    }
}

/// One raw journal line as read from the fixture file: either a parsed
/// JSON record or an unparseable one. Keeping corruption explicit is
/// what makes it detectable instead of silently dropped.
#[derive(Debug, Clone)]
pub(crate) enum RawJournalLine {
    Record(serde_json::Value),
    Corrupt,
}

/// Builds the normalized drag trace from the validated interval
/// records, in journal order. Records that are neither capture
/// protocol markers nor drag-relevant mouse messages — focus and
/// activation noise the fixture legitimately journals — are part of
/// the interval but not of the judgment.
fn build_drag_trace(interval: &[&&serde_json::Value]) -> Vec<DragEvent> {
    let mut trace = Vec::new();
    for record in interval {
        let capture = record["capture"].as_u64().unwrap_or(0);
        if let Some(marker) = record["capture_test"].as_str() {
            match marker {
                "start" => trace.push(DragEvent::Start { owner: capture }),
                "end" => trace.push(DragEvent::End { owner: capture }),
                _ => {}
            }
            continue;
        }
        let event = record["event"]
            .as_str()
            .or_else(|| record["capture_event"].as_str());
        if record["msg"].as_str() == Some("fixture_capture")
            || record.get("capture_event").is_some()
        {
            match event {
                Some("set") => trace.push(DragEvent::CaptureSet { owner: capture }),
                Some("release") => trace.push(DragEvent::CaptureRelease),
                _ => {}
            }
            continue;
        }
        let Some((msg, wp, lp)) = decode_message(record) else {
            // Recorded noise traffic (focus, keys, activation) is part
            // of the interval but not of the drag judgment.
            continue;
        };
        let (x, y) = crate::input_lp::lp_xy(lp);
        let lbutton = wp & 0x0001 != 0;
        match msg {
            "WM_MOUSEMOVE" => trace.push(DragEvent::MouseMove {
                x,
                y,
                owner: capture,
                lbutton,
            }),
            "WM_LBUTTONDOWN" => trace.push(DragEvent::ButtonDown {
                x,
                y,
                owner: capture,
            }),
            "WM_LBUTTONUP" => trace.push(DragEvent::ButtonUp {
                x,
                y,
                owner: capture,
                lbutton,
            }),
            "WM_CAPTURECHANGED" => trace.push(DragEvent::CaptureChanged),
            _ => {}
        }
    }
    trace
}

/// Validates the capture-test interval in the raw journal window and
/// extracts the normalized drag trace. Pure: the input is the raw
/// lines after the lane's journal mark, the output is either an
/// integrity fault (each mapping to `Inconclusive`) or the ordered
/// trace plus interval metadata for the evidence record.
///
/// Integrity contract:
///
/// * exactly one start marker and exactly one end marker for this
///   attempt; a missing either means the post never confirmed —
///   completion never depends on a synchronous send or a sleep alone;
/// * every sequence number between the start and end records inclusive
///   appears exactly once (pre-write numbering makes a dropped write a
///   visible gap);
/// * every record inside the interval carries this attempt id and the
///   editor HWND — anything else is foreign contamination;
/// * no record in the interval carries the fixture's sticky
///   overflow/write-failure flag;
/// * no unparseable line exists in the window.
pub(crate) fn validate_capture_interval(
    lines: &[RawJournalLine],
    attempt: u32,
    editor: u64,
) -> Result<(Vec<DragEvent>, IntervalMeta), IntervalFault> {
    // The end marker closes the measurement interval: everything the
    // proof depends on precedes it in journal order, so traffic the
    // lane generates afterwards is outside the window entirely.
    let end_pos = lines.iter().position(|line| {
        matches!(line, RawJournalLine::Record(value)
            if value["capture_test"].as_str() == Some("end")
                && value["attempt"].as_u64() == Some(u64::from(attempt)))
    });
    let Some(end_pos) = end_pos else {
        return Err(IntervalFault::EndUnconfirmed);
    };
    let lines = &lines[..=end_pos];
    if lines
        .iter()
        .any(|line| matches!(line, RawJournalLine::Corrupt))
    {
        return Err(IntervalFault::JournalCorrupt);
    }
    let records: Vec<&serde_json::Value> = lines
        .iter()
        .filter_map(|line| match line {
            RawJournalLine::Record(value) => Some(value),
            RawJournalLine::Corrupt => None,
        })
        .collect();
    let is_marker = |record: &&serde_json::Value, name: &str| {
        record["capture_test"].as_str() == Some(name)
            && record["attempt"].as_u64() == Some(u64::from(attempt))
    };
    let starts: Vec<&&serde_json::Value> = records
        .iter()
        .filter(|record| is_marker(record, "start"))
        .collect();
    let ends: Vec<&&serde_json::Value> = records
        .iter()
        .filter(|record| is_marker(record, "end"))
        .collect();
    if starts.len() != 1 {
        return Err(IntervalFault::StartUnconfirmed);
    }
    if ends.len() != 1 {
        return Err(IntervalFault::JournalCorrupt);
    }
    let start_seq = starts[0]["seq"].as_u64().unwrap_or(0);
    let end_seq = ends[0]["seq"].as_u64().unwrap_or(0);
    // Complete-interval check: every sequence number in [start, end]
    // exactly once. Records outside the interval are not part of the
    // measurement at all.
    let interval: Vec<&&serde_json::Value> = records
        .iter()
        .filter(|record| {
            record["seq"]
                .as_u64()
                .is_some_and(|seq| seq >= start_seq && seq <= end_seq)
        })
        .collect();
    let expected = end_seq - start_seq + 1;
    if interval.len() as u64 != expected {
        return Err(IntervalFault::JournalGap);
    }
    let mut seen = std::collections::BTreeSet::new();
    for record in &interval {
        let Some(seq) = record["seq"].as_u64() else {
            return Err(IntervalFault::JournalCorrupt);
        };
        if !seen.insert(seq) {
            return Err(IntervalFault::JournalGap);
        }
        if record["attempt"].as_u64() != Some(u64::from(attempt))
            || record["hwnd"].as_u64() != Some(editor)
        {
            return Err(IntervalFault::ForeignRecord);
        }
        if record["journal_fault"].as_bool() == Some(true) {
            return Err(IntervalFault::JournalWriteFault);
        }
    }

    let trace = build_drag_trace(&interval);
    Ok((
        trace,
        IntervalMeta {
            start_seq,
            end_seq,
            records: interval.len(),
        },
    ))
}

/// Interval bookkeeping echoed into the evidence record so reviewers
/// can audit completeness without re-walking the raw journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IntervalMeta {
    pub start_seq: u64,
    pub end_seq: u64,
    pub records: usize,
}

/// Decodes one journal record into (message name, wparam, lparam)
/// across the two fixture journal dialects: VST3 hex strings with a
/// string message name, CLAP integers with a numeric message id.
fn decode_message(record: &serde_json::Value) -> Option<(&'static str, u32, u32)> {
    if let Some(name) = record["msg"].as_str() {
        if !name.starts_with("WM_") {
            return None;
        }
        let wp = parse_hex_u32(record["wp"].as_str()?)?;
        let lp = parse_hex_u32(record["lp"].as_str()?)?;
        return Some((leak_name(name)?, wp, lp));
    }
    let id = u32::try_from(record["msg"].as_u64()?).ok()?;
    let name = crate::input_lp::mouse_message_name(id)?;
    let wp = u32::try_from(record["wp"].as_u64()?).ok()?;
    let lp = u32::try_from(record["lp"].as_u64()?).ok()?;
    Some((name, wp, lp))
}

fn parse_hex_u32(text: &str) -> Option<u32> {
    u32::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}

/// Maps the small fixed set of journal message names to statics so the
/// trace type stays `Copy`-friendly and allocation-free.
fn leak_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "WM_MOUSEMOVE" => "WM_MOUSEMOVE",
        "WM_LBUTTONDOWN" => "WM_LBUTTONDOWN",
        "WM_LBUTTONUP" => "WM_LBUTTONUP",
        "WM_CAPTURECHANGED" => "WM_CAPTURECHANGED",
        _ => return None,
    })
}

#[cfg(test)]
#[expect(clippy::too_many_lines)]
mod tests {
    use super::*;

    const EDITOR: u64 = 0xE0E0;
    const OUTSIDE: (i32, i32) = (413, 146);
    const TOL: i32 = 5;

    fn start() -> DragEvent {
        DragEvent::Start { owner: 0 }
    }
    fn set() -> DragEvent {
        DragEvent::CaptureSet { owner: EDITOR }
    }
    fn down() -> DragEvent {
        DragEvent::ButtonDown {
            x: 100,
            y: 146,
            owner: 0,
        }
    }
    fn valid_move() -> DragEvent {
        DragEvent::MouseMove {
            x: OUTSIDE.0,
            y: OUTSIDE.1,
            owner: EDITOR,
            lbutton: true,
        }
    }
    fn valid_up() -> DragEvent {
        DragEvent::ButtonUp {
            x: OUTSIDE.0,
            y: OUTSIDE.1,
            owner: EDITOR,
            lbutton: false,
        }
    }
    fn end(owner: u64) -> DragEvent {
        DragEvent::End { owner }
    }
    fn release() -> DragEvent {
        DragEvent::CaptureRelease
    }
    fn changed() -> DragEvent {
        DragEvent::CaptureChanged
    }

    fn classify(trace: &[DragEvent]) -> DragClassification {
        classify_drag(trace, EDITOR, OUTSIDE, TOL)
    }

    /// One row of the verdict table: a named trace shape and the exact
    /// verdict + reason the classifier must produce. Every branch the
    /// judgment spec names is reproduced here before any real window
    /// runs — missing confirmations, reversal, re-acquisition, invalid
    /// up followed by release, normal release, non-delivery, early
    /// loss, duplicates, coordinate/button invalidity, partial
    /// delivery, and release-unconfirmed.
    #[test]
    fn table_driven_verdicts() {
        let pass_trace = vec![
            start(),
            down(),
            set(),
            valid_move(),
            valid_up(),
            changed(),
            release(),
            end(0),
        ];
        let blind_trace = vec![start(), down(), set(), end(EDITOR)];
        let cases: Vec<(&str, Vec<DragEvent>, DragVerdict, &str)> = vec![
            (
                "normal-release-pass",
                pass_trace.clone(),
                DragVerdict::Pass,
                "drag-continued-and-released",
            ),
            // The dedupe case: capturechanged + release after a valid
            // up is one release — same trace without the release
            // marker still passes on the capturechanged alone.
            (
                "release-by-capturechanged-only",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    valid_up(),
                    changed(),
                    end(0),
                ],
                DragVerdict::Pass,
                "drag-continued-and-released",
            ),
            (
                "non-delivery-proves-capture-blind",
                blind_trace.clone(),
                DragVerdict::FailCaptureBlind,
                "capture-blind-proven",
            ),
            (
                "non-delivery-with-end-owner-lost-is-inconclusive",
                vec![start(), down(), set(), end(0)],
                DragVerdict::Inconclusive,
                "end-owner-mismatch",
            ),
            (
                "order-reversed",
                vec![start(), down(), set(), valid_up(), valid_move(), end(0)],
                DragVerdict::FailDelivery,
                "order-reversed",
            ),
            (
                "reacquisition-inconclusive",
                vec![start(), down(), set(), changed(), set(), end(EDITOR)],
                DragVerdict::Inconclusive,
                "capture-reacquired",
            ),
            (
                "early-loss-inconclusive",
                vec![start(), down(), set(), changed(), end(0)],
                DragVerdict::Inconclusive,
                "capture-lost-early",
            ),
            // The invalid up then release case: the release must not
            // overwrite the delivery failure into NotRun.
            (
                "invalid-up-then-release-stays-fail",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    DragEvent::ButtonUp {
                        x: 10,
                        y: 10,
                        owner: EDITOR,
                        lbutton: false,
                    },
                    release(),
                    end(0),
                ],
                DragVerdict::FailDelivery,
                "up-coordinate-mismatch",
            ),
            (
                "invalid-move-coordinate",
                vec![
                    start(),
                    down(),
                    set(),
                    DragEvent::MouseMove {
                        x: 50,
                        y: 50,
                        owner: EDITOR,
                        lbutton: true,
                    },
                    end(EDITOR),
                ],
                DragVerdict::FailDelivery,
                "move-coordinate-mismatch",
            ),
            (
                "invalid-move-button",
                vec![
                    start(),
                    down(),
                    set(),
                    DragEvent::MouseMove {
                        x: OUTSIDE.0,
                        y: OUTSIDE.1,
                        owner: EDITOR,
                        lbutton: false,
                    },
                    end(EDITOR),
                ],
                DragVerdict::FailDelivery,
                "move-button-state-invalid",
            ),
            (
                "invalid-up-button",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    DragEvent::ButtonUp {
                        x: OUTSIDE.0,
                        y: OUTSIDE.1,
                        owner: EDITOR,
                        lbutton: true,
                    },
                    end(0),
                ],
                DragVerdict::FailDelivery,
                "up-button-state-invalid",
            ),
            (
                "move-owner-mismatch",
                vec![
                    start(),
                    down(),
                    set(),
                    DragEvent::MouseMove {
                        x: OUTSIDE.0,
                        y: OUTSIDE.1,
                        owner: 0,
                        lbutton: true,
                    },
                    end(EDITOR),
                ],
                DragVerdict::FailDelivery,
                "move-owner-mismatch",
            ),
            (
                "duplicate-move",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    valid_move(),
                    valid_up(),
                    release(),
                    end(0),
                ],
                DragVerdict::FailDelivery,
                "duplicate-delivery",
            ),
            (
                "partial-move-only",
                vec![start(), down(), set(), valid_move(), end(EDITOR)],
                DragVerdict::FailDelivery,
                "partial-delivery",
            ),
            (
                "partial-up-only",
                vec![start(), down(), set(), valid_up(), release(), end(0)],
                DragVerdict::FailDelivery,
                "partial-delivery",
            ),
            (
                "missing-set",
                vec![start(), down(), end(0)],
                DragVerdict::Inconclusive,
                "set-unconfirmed",
            ),
            (
                "set-wrong-owner",
                vec![
                    start(),
                    down(),
                    DragEvent::CaptureSet { owner: 0xFFFF },
                    end(0),
                ],
                DragVerdict::Inconclusive,
                "set-not-editor-owned",
            ),
            (
                "release-unconfirmed-after-valid-up",
                vec![start(), down(), set(), valid_move(), valid_up(), end(0)],
                DragVerdict::Inconclusive,
                "release-unconfirmed",
            ),
        ];
        for (name, trace, verdict, reason) in cases {
            let got = classify(&trace);
            assert_eq!(
                (got.verdict, got.reason),
                (verdict, reason),
                "case {name}: {got:?}"
            );
        }
    }

    #[test]
    fn raw_counts_precede_validity() {
        // A wrong-coordinate move still counts as a raw move, so the
        // capture-blind proof — which requires zero raws — cannot
        // accidentally form.
        let trace = vec![
            start(),
            down(),
            set(),
            DragEvent::MouseMove {
                x: 1,
                y: 1,
                owner: EDITOR,
                lbutton: true,
            },
            end(EDITOR),
        ];
        let got = classify(&trace);
        assert_eq!(got.raw_moves, 1);
        assert_eq!(got.verdict, DragVerdict::FailDelivery);
    }

    #[test]
    fn valid_up_after_invalid_up_is_still_delivery_failure() {
        // The first invalid up is decisive; a later valid up cannot
        // launder the trace into a pass.
        let trace = vec![
            start(),
            down(),
            set(),
            valid_move(),
            DragEvent::ButtonUp {
                x: 5,
                y: 5,
                owner: EDITOR,
                lbutton: false,
            },
            valid_up(),
            release(),
            end(0),
        ];
        let got = classify(&trace);
        assert_eq!(got.verdict, DragVerdict::FailDelivery);
    }

    fn interval_lines(
        attempt: u32,
        editor: u64,
        specs: &[(u64, &str, u64)],
    ) -> Vec<RawJournalLine> {
        specs
            .iter()
            .map(|(seq, kind, capture)| {
                let mut map = serde_json::Map::new();
                map.insert("seq".into(), serde_json::json!(seq));
                map.insert("hwnd".into(), serde_json::json!(editor));
                map.insert("attempt".into(), serde_json::json!(attempt));
                map.insert("capture".into(), serde_json::json!(capture));
                match *kind {
                    "start" => {
                        map.insert("capture_test".into(), serde_json::json!("start"));
                    }
                    "end" => {
                        map.insert("capture_test".into(), serde_json::json!("end"));
                    }
                    "set" => {
                        map.insert("msg".into(), serde_json::json!("fixture_capture"));
                        map.insert("event".into(), serde_json::json!("set"));
                    }
                    "release" => {
                        map.insert("msg".into(), serde_json::json!("fixture_capture"));
                        map.insert("event".into(), serde_json::json!("release"));
                    }
                    _ => {}
                }
                RawJournalLine::Record(serde_json::Value::Object(map))
            })
            .collect()
    }

    #[test]
    fn interval_integrity_table() {
        let good = interval_lines(
            7,
            EDITOR,
            &[(10, "start", 0), (11, "set", EDITOR), (12, "end", EDITOR)],
        );
        let (trace, meta) = validate_capture_interval(&good, 7, EDITOR).unwrap();
        assert_eq!(meta.start_seq, 10);
        assert_eq!(meta.end_seq, 12);
        assert_eq!(meta.records, 3);
        assert_eq!(
            trace,
            vec![
                DragEvent::Start { owner: 0 },
                DragEvent::CaptureSet { owner: EDITOR },
                DragEvent::End { owner: EDITOR },
            ]
        );

        // Gap: seq 11 missing.
        let gapped = interval_lines(7, EDITOR, &[(10, "start", 0), (12, "end", EDITOR)]);
        assert_eq!(
            validate_capture_interval(&gapped, 7, EDITOR),
            Err(IntervalFault::JournalGap)
        );
        // The reason strings are the machine-readable vocabulary the
        // evidence rows carry — pin every one.
        assert_eq!(IntervalFault::JournalGap.reason(), "journal-gap");
        assert_eq!(IntervalFault::StartUnconfirmed.reason(), "start-unconfirmed");
        assert_eq!(IntervalFault::EndUnconfirmed.reason(), "end-unconfirmed");
        assert_eq!(IntervalFault::JournalCorrupt.reason(), "journal-corrupt");
        assert_eq!(IntervalFault::ForeignRecord.reason(), "foreign-record");
        assert_eq!(IntervalFault::JournalWriteFault.reason(), "journal-fault");

        // Missing start.
        let no_start = interval_lines(7, EDITOR, &[(11, "set", EDITOR), (12, "end", EDITOR)]);
        assert_eq!(
            validate_capture_interval(&no_start, 7, EDITOR),
            Err(IntervalFault::StartUnconfirmed)
        );

        // Corruption inside the window invalidates; corruption after
        // the end marker is outside the measurement entirely.
        let mut corrupt = good.clone();
        corrupt.insert(1, RawJournalLine::Corrupt);
        assert_eq!(
            validate_capture_interval(&corrupt, 7, EDITOR),
            Err(IntervalFault::JournalCorrupt)
        );
        let mut trailing = good.clone();
        trailing.push(RawJournalLine::Corrupt);
        assert!(validate_capture_interval(&trailing, 7, EDITOR).is_ok());

        // No end marker at all: the post never confirmed.
        let no_end_lines = interval_lines(7, EDITOR, &[(10, "start", 0), (11, "set", EDITOR)]);
        assert_eq!(
            validate_capture_interval(&no_end_lines, 7, EDITOR),
            Err(IntervalFault::EndUnconfirmed)
        );

        // Foreign attempt inside the interval.
        let mut foreign = good.clone();
        if let RawJournalLine::Record(value) = &mut foreign[1] {
            value["attempt"] = serde_json::json!(999);
        }
        assert_eq!(
            validate_capture_interval(&foreign, 7, EDITOR),
            Err(IntervalFault::ForeignRecord)
        );

        // Sticky journal fault flag.
        let mut faulted = good.clone();
        if let RawJournalLine::Record(value) = &mut faulted[1] {
            value["journal_fault"] = serde_json::json!(true);
        }
        assert_eq!(
            validate_capture_interval(&faulted, 7, EDITOR),
            Err(IntervalFault::JournalWriteFault)
        );
    }
}
