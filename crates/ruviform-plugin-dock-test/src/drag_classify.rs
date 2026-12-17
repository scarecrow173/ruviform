//! Pure classifier for the RF1732 outside-drag capture-measurement
//! interval. Everything here is a pure function over a normalized
//! event trace — no I/O, no Win32 — so every verdict branch is
//! reproducible in table-driven unit tests before any real window
//! runs. Pass is only the unique ordered chain `Start < ButtonDown <
//! CaptureSet(editor) < valid Move < valid Up < Release < End(released)`;
//! the proof of capture-blindness is only one specific terminal shape
//! (complete interval, zero raw move/up deliveries, no mid-sequence
//! loss, editor still owning capture at the end marker).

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

/// The scan-pass findings over one trace: exact positions for every
/// protocol event, plus the delivery-validity facts the decision tree
/// evaluates. The classifier first establishes the protocol premise
/// (one start, one down, one editor-owned set, one end, in order), then
/// rejects malformed delivery, and only then accepts one of the two
/// exact terminal shapes.
#[derive(Default)]
struct Scan {
    start_positions: Vec<usize>,
    down_positions: Vec<usize>,
    set_positions: Vec<usize>,
    editor_set_positions: Vec<usize>,
    release_positions: Vec<usize>,
    changed_positions: Vec<usize>,
    end_positions: Vec<usize>,
    move_positions: Vec<usize>,
    up_positions: Vec<usize>,
    valid_move_positions: Vec<usize>,
    valid_up_positions: Vec<usize>,
    invalid_move: Option<&'static str>,
    invalid_up: Option<&'static str>,
}

/// Single pass over the trace in journal order. Validity is per-record:
/// editor-owned, signed-coordinate match against the outside point,
/// `MK_LBUTTON` held for the move and released for the up.
fn scan_drag_trace(trace: &[DragEvent], editor: u64, outside: (i32, i32), tolerance: i32) -> Scan {
    let near = |x: i32, y: i32| {
        u32::try_from(tolerance)
            .is_ok_and(|limit| x.abs_diff(outside.0) <= limit && y.abs_diff(outside.1) <= limit)
    };
    let mut scan = Scan::default();
    for (index, event) in trace.iter().enumerate() {
        match *event {
            DragEvent::Start { .. } => scan.start_positions.push(index),
            DragEvent::ButtonDown { .. } => scan.down_positions.push(index),
            DragEvent::End { .. } => scan.end_positions.push(index),
            DragEvent::CaptureSet { owner } => {
                scan.set_positions.push(index);
                if owner == editor {
                    scan.editor_set_positions.push(index);
                }
            }
            DragEvent::CaptureRelease => scan.release_positions.push(index),
            DragEvent::CaptureChanged => scan.changed_positions.push(index),
            DragEvent::MouseMove {
                x,
                y,
                owner,
                lbutton,
            } => {
                scan.move_positions.push(index);
                let valid = owner == editor && lbutton && near(x, y);
                if valid {
                    scan.valid_move_positions.push(index);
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
                scan.up_positions.push(index);
                let valid = owner == editor && !lbutton && near(x, y);
                if valid {
                    scan.valid_up_positions.push(index);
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
        }
    }
    scan
}

fn single(positions: &[usize]) -> Option<usize> {
    (positions.len() == 1).then(|| positions[0])
}

/// The only passing terminal shape: one start, down, editor-owned set,
/// valid move, valid up, release, and released end in exactly that
/// order. A capture-changed record immediately inside the up→release
/// transition is part of that release, not an independent loss.
fn exact_pass_trace(scan: &Scan, trace_len: usize, end_owner: u64) -> bool {
    if end_owner != 0 || scan.changed_positions.len() > 1 {
        return false;
    }
    if trace_len != 7 + scan.changed_positions.len() {
        return false;
    }
    let (Some(start), Some(down), Some(set), Some(end)) = (
        single(&scan.start_positions),
        single(&scan.down_positions),
        single(&scan.editor_set_positions),
        single(&scan.end_positions),
    ) else {
        return false;
    };
    let (Some(mv), Some(up), Some(release)) = (
        single(&scan.valid_move_positions),
        single(&scan.valid_up_positions),
        single(&scan.release_positions),
    ) else {
        return false;
    };
    if scan.move_positions != scan.valid_move_positions
        || scan.up_positions != scan.valid_up_positions
        || scan.set_positions != scan.editor_set_positions
    {
        return false;
    }
    if !(start < down && down < set && set < mv && mv < up && up < release && release < end) {
        return false;
    }
    scan.changed_positions
        .first()
        .is_none_or(|changed| up < *changed && *changed < release)
}

/// The only non-delivery proof: a complete start→down→set→end interval,
/// capture still editor-owned at end, and zero raw move/up deliveries.
fn exact_blind_trace(scan: &Scan, trace_len: usize, editor: u64, end_owner: u64) -> bool {
    if end_owner != editor || trace_len != 4 {
        return false;
    }
    if !scan.move_positions.is_empty()
        || !scan.up_positions.is_empty()
        || !scan.release_positions.is_empty()
        || !scan.changed_positions.is_empty()
    {
        return false;
    }
    let (Some(start), Some(down), Some(set), Some(end)) = (
        single(&scan.start_positions),
        single(&scan.down_positions),
        single(&scan.editor_set_positions),
        single(&scan.end_positions),
    ) else {
        return false;
    };
    scan.set_positions == scan.editor_set_positions && start < down && down < set && set < end
}

/// Release/capture-changed before the first raw up is capture loss.
/// After any raw up — even an invalid one — the same records are the
/// fixture's response to that up, so a delivery defect stays decisive.
fn loss_before_up(scan: &Scan) -> bool {
    let first_up = scan.up_positions.first().copied();
    scan.release_positions
        .iter()
        .chain(scan.changed_positions.iter())
        .any(|pos| first_up.is_none_or(|up| *pos < up))
}

#[derive(Clone, Copy)]
struct ProtocolPositions {
    set: usize,
    end: usize,
}

/// Validates the non-delivery protocol premise and returns the two
/// positions later stages need. Every fault here means the measurement
/// itself was insufficient, never that the wire is defective.
fn protocol_positions(scan: &Scan) -> Result<ProtocolPositions, &'static str> {
    if scan.set_positions.is_empty() {
        return Err("set-unconfirmed");
    }
    if scan.editor_set_positions.is_empty() {
        return Err("set-not-editor-owned");
    }
    if scan.set_positions.len() != 1 {
        return Err("capture-reacquired");
    }
    if scan.start_positions.is_empty() {
        return Err("start-unconfirmed");
    }
    if scan.down_positions.is_empty() {
        return Err("down-unconfirmed");
    }
    if scan.end_positions.is_empty() {
        return Err("end-unconfirmed");
    }
    if scan.start_positions.len() != 1
        || scan.down_positions.len() != 1
        || scan.end_positions.len() != 1
    {
        return Err("duplicate-protocol-event");
    }
    let start = scan.start_positions[0];
    let down = scan.down_positions[0];
    let set = scan.editor_set_positions[0];
    let end = scan.end_positions[0];
    if !(start < down && down < set && set < end) {
        return Err("protocol-order-invalid");
    }
    Ok(ProtocolPositions { set, end })
}

/// Delivery defects are decisive wire evidence: reversal, duplicates,
/// invalid records, pre-set delivery, and partial delivery.
fn delivery_fault(scan: &Scan, set: usize) -> Option<&'static str> {
    if let (Some(mv), Some(up)) = (scan.move_positions.first(), scan.up_positions.first())
        && up < mv
    {
        return Some("order-reversed");
    }
    if scan.move_positions.len() > 1 || scan.up_positions.len() > 1 {
        return Some("duplicate-delivery");
    }
    if let Some(reason) = scan.invalid_move {
        return Some(reason);
    }
    if let Some(reason) = scan.invalid_up {
        return Some(reason);
    }
    if scan
        .move_positions
        .iter()
        .chain(scan.up_positions.iter())
        .any(|pos| *pos < set)
    {
        return Some("delivery-before-set");
    }
    match (scan.move_positions.is_empty(), scan.up_positions.is_empty()) {
        (false, true) | (true, false) => Some("partial-delivery"),
        _ => None,
    }
}

/// Resolves the terminal shape after premise and delivery defects are
/// ruled out. Only the two exact shapes may prove Pass or capture
/// blindness; every other malformed ordering remains inconclusive.
fn terminal_verdict(
    scan: &Scan,
    positions: ProtocolPositions,
    trace_len: usize,
    editor: u64,
    end_owner: u64,
) -> (DragVerdict, &'static str) {
    if loss_before_up(scan) {
        return (DragVerdict::Inconclusive, "capture-lost-early");
    }
    if exact_pass_trace(scan, trace_len, end_owner) {
        return (DragVerdict::Pass, "drag-continued-and-released");
    }
    if exact_blind_trace(scan, trace_len, editor, end_owner) {
        return (DragVerdict::FailCaptureBlind, "capture-blind-proven");
    }
    if scan.move_positions.is_empty() && scan.up_positions.is_empty() {
        return if end_owner == editor {
            (DragVerdict::Inconclusive, "protocol-order-invalid")
        } else {
            (DragVerdict::Inconclusive, "end-owner-mismatch")
        };
    }
    if scan.valid_move_positions.len() == 1 && scan.valid_up_positions.len() == 1 {
        let up = scan.valid_up_positions[0];
        let release_in_interval = scan
            .release_positions
            .iter()
            .any(|release| up < *release && *release < positions.end);
        if !release_in_interval {
            return (DragVerdict::Inconclusive, "release-unconfirmed");
        }
        if end_owner != 0 {
            return (DragVerdict::Inconclusive, "end-owner-mismatch");
        }
        return (DragVerdict::Inconclusive, "protocol-order-invalid");
    }
    (DragVerdict::FailDelivery, "partial-delivery")
}

/// Classifies one capture-test trace against the strict ordered
/// judgment chain.
///
/// * `editor` — the editor HWND the capture must belong to.
/// * `outside` — the outside point in signed editor client
///   coordinates; valid deliveries must land within `tolerance`.
///
/// Branch contract (pinned by the table-driven tests below):
///
/// * Pass is only the unique ordered shape `Start < ButtonDown <
///   CaptureSet(editor) < valid Move < valid Up < Release <
///   End(released)`. The synchronous `WM_CAPTURECHANGED` immediately
///   inside the up→release transition is part of the release.
/// * `FailCaptureBlind` is only the complete ordered shape `Start <
///   ButtonDown < CaptureSet(editor) < End(editor)` with zero raw
///   moves, zero raw ups, and no capture loss.
/// * Order reversal, duplicates, coordinate/button/owner-invalid
///   deliveries, pre-set delivery, and one-sided delivery are
///   `FailDelivery` — never a capture-blindness proof. A release right
///   after an invalid up is the fixture's correct response to that up
///   and must not reclassify the outcome as inconclusive.
/// * Missing or duplicated protocol events, capture re-acquisition,
///   early loss, malformed release/end ordering, and wrong capture
///   ownership at a proof boundary are `Inconclusive`.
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
    let scan = scan_drag_trace(trace, editor, outside, tolerance);
    let (verdict, reason) = match protocol_positions(&scan) {
        Err(reason) => (DragVerdict::Inconclusive, reason),
        Ok(positions) => delivery_fault(&scan, positions.set).map_or_else(
            || terminal_verdict(&scan, positions, trace.len(), editor, end_owner),
            |reason| (DragVerdict::FailDelivery, reason),
        ),
    };
    DragClassification {
        verdict,
        reason,
        raw_moves,
        raw_ups,
        end_owner,
    }
}

/// The single place the evidence row's final verdict, machine-readable
/// reason, and capture-blind proof flag are decided. Pure: every lane
/// outcome — the premise-invalid early return, the interval-integrity
/// fault, and the classified measurement — funnels through here, and
/// the downstream adoption blocker reads only what this function
/// produces.
///
/// Precedence:
///
/// * a wire send error is a measured wire failure regardless of what
///   the journal shows: `(Fail, wire-send-error, false)`;
/// * a drag-shaped delivery that trickled in after the end marker
///   invalidates the interval timing, never the wire: `(NotRun,
///   late-delivery-after-end, false)`;
/// * otherwise the classification converts directly, and only
///   `FailCaptureBlind` carries the proof flag.
pub(crate) fn final_outcome(
    wire_send_error: bool,
    late_delivery: bool,
    verdict: DragVerdict,
    reason: &'static str,
) -> (&'static str, &'static str, bool) {
    if wire_send_error {
        return ("Fail", "wire-send-error", false);
    }
    if late_delivery {
        return ("NotRun", "late-delivery-after-end", false);
    }
    match verdict {
        DragVerdict::Pass => ("Pass", reason, false),
        DragVerdict::FailCaptureBlind => ("Fail", reason, true),
        DragVerdict::FailDelivery => ("Fail", reason, false),
        DragVerdict::Inconclusive => ("NotRun", reason, false),
    }
}

/// `WM_MOUSEMOVE`/`WM_LBUTTONUP` identity across the two journal
/// dialects — VST3 string names, CLAP numeric message ids. Coordinate
/// and button state are irrelevant here: any such record is a raw
/// delivery the interval timing must account for.
fn is_raw_move_or_up(record: &serde_json::Value) -> bool {
    match record["msg"].as_str() {
        Some("WM_MOUSEMOVE" | "WM_LBUTTONUP") => true,
        _ => matches!(record["msg"].as_u64(), Some(0x0200 | 0x0202)),
    }
}

/// Unlike the post-end timing check, the live interval must also account
/// for every down and capture-loss notification when decoding its payload.
fn is_drag_protocol_message(record: &serde_json::Value) -> bool {
    is_raw_move_or_up(record)
        || matches!(
            record["msg"].as_str(),
            Some("WM_LBUTTONDOWN" | "WM_CAPTURECHANGED")
        )
        || matches!(record["msg"].as_u64(), Some(0x0201 | 0x0215))
}

/// Scans the snapshotted journal window for a delivery that arrived
/// only after the end marker. Pure over the raw lines. The input must
/// be exactly the snapshot taken before the next operation starts —
/// inside that boundary every move/up belongs to this measurement, so
/// any post-end move/up carrying this attempt id counts regardless of
/// coordinates or button state; filtering by coordinates would let a
/// late, mis-delivered move pass as a clean non-delivery. Subsequent
/// operations never mix in because they are journaled only after the
/// snapshot exists, never because their coordinates differ.
///
/// A corrupt line after the end marker is indistinguishable from a
/// late delivery the proof depends on, so it invalidates the timing
/// certification identically — the non-delivery proof is impossible
/// either way.
pub(crate) fn late_delivery_after_end(lines: &[RawJournalLine], attempt: u32) -> bool {
    let end_pos = lines.iter().position(|line| {
        matches!(line, RawJournalLine::Record(value)
            if value["capture_test"].as_str() == Some("end")
                && value["attempt"].as_u64() == Some(u64::from(attempt)))
    });
    let Some(end_pos) = end_pos else {
        return false;
    };
    lines.iter().skip(end_pos + 1).any(|line| match line {
        RawJournalLine::Corrupt => true,
        RawJournalLine::Record(value) => {
            value["attempt"].as_u64() == Some(u64::from(attempt)) && is_raw_move_or_up(value)
        }
    })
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
    let expected = end_seq
        .checked_sub(start_seq)
        .and_then(|span| span.checked_add(1))
        .ok_or(IntervalFault::JournalGap)?;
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

/// The fixture's own incarnation, bound to the independently observed OS
/// owner PID/TID and editor HWND. Never use the dispatcher's thread here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CaptureIdentity {
    pub(crate) hwnd: u64,
    pub(crate) pid: u32,
    pub(crate) tid: u32,
    pub(crate) generation: u64,
}

impl CaptureIdentity {
    pub(crate) fn from_marker(
        record: &serde_json::Value,
        hwnd: u64,
        pid: u32,
        tid: u32,
    ) -> Option<Self> {
        let identity = Self {
            hwnd,
            pid,
            tid,
            generation: record["capture_generation"].as_u64()?,
        };
        (hwnd != 0 && pid != 0 && tid != 0 && identity.generation != 0 && identity.matches(record))
            .then_some(identity)
    }

    pub(crate) fn matches(self, record: &serde_json::Value) -> bool {
        record["hwnd"].as_u64() == Some(self.hwnd)
            && record["capture_pid"].as_u64() == Some(u64::from(self.pid))
            && record["capture_tid"].as_u64() == Some(u64::from(self.tid))
            && record["capture_generation"].as_u64() == Some(self.generation)
    }
}

/// Live #1763 measurements require identity on *every* interval record,
/// not just a single capture-set marker. Legacy evidence is still readable
/// with the original validator, never implicitly upgraded to this contract.
pub(crate) fn validate_bound_interval(
    lines: &[RawJournalLine],
    attempt: u32,
    identity: CaptureIdentity,
) -> Result<(Vec<DragEvent>, IntervalMeta), IntervalFault> {
    let mut open = false;
    let mut closed = false;
    let mut last = None;
    for line in lines {
        let RawJournalLine::Record(record) = line else {
            // A corrupt row after the terminal marker could be a late delivery.
            return Err(IntervalFault::JournalCorrupt);
        };
        let marker = record["capture_test"].as_str();
        let ours = record["attempt"].as_u64() == Some(u64::from(attempt));
        if ours && marker == Some("start") {
            if open || closed || record["capture"].as_u64() != Some(0) {
                return Err(IntervalFault::JournalCorrupt);
            }
            open = true;
        }
        if !open && ours && marker == Some("end") {
            return Err(IntervalFault::JournalCorrupt);
        }
        if !open && !closed {
            continue;
        }
        // Every row from start through the snapshot, including post-end
        // noise, must account for its sequence and sticky write status.
        // Otherwise a missing row could have held a late move or up.
        if record["journal_fault"].as_bool() != Some(false) {
            return Err(IntervalFault::JournalWriteFault);
        }
        let seq = record["seq"]
            .as_u64()
            .ok_or(IntervalFault::JournalCorrupt)?;
        if last.is_some_and(|prior: u64| prior.checked_add(1) != Some(seq)) {
            return Err(IntervalFault::JournalGap);
        }
        last = Some(seq);
        if closed {
            if record["attempt"].as_u64().is_none() {
                return Err(IntervalFault::JournalCorrupt);
            }
            continue;
        }
        if !ours || !identity.matches(record) {
            return Err(IntervalFault::ForeignRecord);
        }
        if record["capture"].as_u64().is_none()
            || (is_drag_protocol_message(record) && decode_message(record).is_none())
        {
            return Err(IntervalFault::JournalCorrupt);
        }
        if marker == Some("end") {
            open = false;
            closed = true;
        }
    }
    validate_capture_interval(lines, attempt, identity.hwnd)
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
    /// runs — missing confirmations, reversal, pre-set delivery,
    /// re-acquisition, invalid up followed by release, normal release,
    /// release boundary ordering, non-delivery, early loss, duplicates,
    /// coordinate/button invalidity, partial delivery, and
    /// release-unconfirmed.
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
            // Capturechanged after the up is part of the release
            // transition, never a substitute for the fixture's own
            // release confirmation.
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
                DragVerdict::Inconclusive,
                "release-unconfirmed",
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
            // Regression: the scanner once ignored the set's position,
            // so this exact out-of-order shape was a false Pass.
            (
                "late-set-after-release-is-not-pass",
                vec![
                    start(),
                    down(),
                    valid_move(),
                    valid_up(),
                    release(),
                    set(),
                    end(0),
                ],
                DragVerdict::FailDelivery,
                "delivery-before-set",
            ),
            (
                "move-before-set",
                vec![
                    start(),
                    down(),
                    valid_move(),
                    set(),
                    valid_up(),
                    changed(),
                    release(),
                    end(0),
                ],
                DragVerdict::FailDelivery,
                "delivery-before-set",
            ),
            (
                "missing-down-is-inconclusive",
                vec![
                    start(),
                    set(),
                    valid_move(),
                    valid_up(),
                    changed(),
                    release(),
                    end(0),
                ],
                DragVerdict::Inconclusive,
                "down-unconfirmed",
            ),
            (
                "release-before-up-is-capture-loss",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    release(),
                    valid_up(),
                    end(0),
                ],
                DragVerdict::Inconclusive,
                "capture-lost-early",
            ),
            (
                "release-after-end-is-not-in-interval",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    valid_up(),
                    changed(),
                    end(EDITOR),
                    release(),
                ],
                DragVerdict::Inconclusive,
                "release-unconfirmed",
            ),
            (
                "end-still-captured-is-not-pass",
                vec![
                    start(),
                    down(),
                    set(),
                    valid_move(),
                    valid_up(),
                    changed(),
                    release(),
                    end(EDITOR),
                ],
                DragVerdict::Inconclusive,
                "end-owner-mismatch",
            ),
            (
                "duplicate-down-is-inconclusive",
                vec![start(), down(), down(), set(), end(EDITOR)],
                DragVerdict::Inconclusive,
                "duplicate-protocol-event",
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
    fn bound_interval_rejects_foreign_owners_stale_generations_and_incomplete_records() {
        let identity = CaptureIdentity {
            hwnd: EDITOR,
            pid: 7,
            tid: 8,
            generation: 9,
        };
        let mut clean = interval_lines(
            5,
            EDITOR,
            &[(10, "start", 0), (11, "set", EDITOR), (12, "end", EDITOR)],
        );
        for line in &mut clean {
            if let RawJournalLine::Record(value) = line {
                value["capture_pid"] = 7.into();
                value["capture_tid"] = 8.into();
                value["capture_generation"] = 9.into();
                value["journal_fault"] = false.into();
            }
        }
        let RawJournalLine::Record(marker) = &clean[0] else {
            unreachable!()
        };
        assert_eq!(
            CaptureIdentity::from_marker(marker, EDITOR, 7, 8),
            Some(identity)
        );
        assert!(CaptureIdentity::from_marker(marker, EDITOR, 7, 42).is_none());
        assert!(validate_bound_interval(&clean, 5, identity).is_ok());
        for field in [
            "hwnd",
            "capture_pid",
            "capture_tid",
            "capture_generation",
            "attempt",
        ] {
            let mut changed = clean.clone();
            if let RawJournalLine::Record(row) = &mut changed[1] {
                row[field] = 42.into();
            }
            assert_eq!(
                validate_bound_interval(&changed, 5, identity),
                Err(IntervalFault::ForeignRecord)
            );
        }
        for field in ["capture", "seq", "journal_fault"] {
            let mut changed = clean.clone();
            if let RawJournalLine::Record(row) = &mut changed[2] {
                row.as_object_mut().unwrap().remove(field);
            }
            assert!(validate_bound_interval(&changed, 5, identity).is_err());
        }
        let mut trailing = clean.clone();
        trailing.push(RawJournalLine::Corrupt);
        assert_eq!(
            validate_bound_interval(&trailing, 5, identity),
            Err(IntervalFault::JournalCorrupt)
        );
        // The bounded snapshot also certifies *no late delivery*: a missing
        // post-end row could have been the move or up. Focus traffic with an
        // intact sequence is harmless and is not an interval protocol event.
        let mut tail = clean.clone();
        let RawJournalLine::Record(mut noise) = tail.last().unwrap().clone() else {
            unreachable!()
        };
        noise.as_object_mut().unwrap().remove("capture_test");
        noise["msg"] = "WM_KILLFOCUS".into();
        noise["seq"] = 13.into();
        tail.push(RawJournalLine::Record(noise.clone()));
        assert_eq!(
            validate_bound_interval(&tail, 5, identity),
            validate_bound_interval(&clean, 5, identity)
        );
        for (field, value, error) in [
            ("seq", serde_json::json!(14), IntervalFault::JournalGap),
            (
                "journal_fault",
                serde_json::json!(true),
                IntervalFault::JournalWriteFault,
            ),
            (
                "attempt",
                serde_json::Value::Null,
                IntervalFault::JournalCorrupt,
            ),
        ] {
            let mut bad = noise.clone();
            bad[field] = value;
            let mut snapshot = clean.clone();
            snapshot.push(RawJournalLine::Record(bad));
            assert_eq!(
                validate_bound_interval(&snapshot, 5, identity),
                Err(error),
                "post-end {field}"
            );
        }
        let mut reversed = clean;
        if let RawJournalLine::Record(row) = &mut reversed[2] {
            row["seq"] = 1.into();
        }
        assert_eq!(
            validate_bound_interval(&reversed, 5, identity),
            Err(IntervalFault::JournalGap)
        );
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
        assert_eq!(
            IntervalFault::StartUnconfirmed.reason(),
            "start-unconfirmed"
        );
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

    /// One mouse-message journal line in the VST3 dialect (string
    /// message name, hex wp/lp), stamped like the fixture stamps every
    /// record while a capture-test attempt is current. The `MAKELPARAM`
    /// packing is defined truncation to the low/high 16 bits — the same
    /// cast the decode side documents in `input_lp`.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn mouse_line(seq: u64, attempt: u32, msg: &str, x: i32, y: i32, wp: u32) -> RawJournalLine {
        let lp = (u32::from(y as u16) << 16) | u32::from(x as u16);
        RawJournalLine::Record(serde_json::json!({
            "seq": seq,
            "hwnd": EDITOR,
            "attempt": attempt,
            "msg": msg,
            "wp": format!("0x{wp:08x}"),
            "lp": format!("0x{lp:08x}"),
            "capture": EDITOR,
            "journal_fault": false,
        }))
    }

    /// The final verdict, reason, and proof flag are decided in exactly
    /// one place. Every send-failure shape collapses into the same wire
    /// failure; late delivery invalidates the timing without indicting
    /// the wire; only a capture-blind classification carries the proof
    /// flag.
    #[test]
    fn final_outcome_table() {
        // A zero-event trace classifies inconclusive on its own — the
        // send-failure cases pin how the wire error overrides it.
        let empty = classify(&[]);
        assert_eq!(empty.verdict, DragVerdict::Inconclusive);
        for (name, wire_error) in [
            ("move-send-failure", true),
            ("up-send-failure", true),
            ("both-send-failures", true),
        ] {
            assert_eq!(
                final_outcome(wire_error, false, empty.verdict, empty.reason),
                ("Fail", "wire-send-error", false),
                "case {name}"
            );
        }
        // Late delivery alone never indicts the wire, even when the
        // classification itself is the capture-blind shape.
        assert_eq!(
            final_outcome(
                false,
                true,
                DragVerdict::FailCaptureBlind,
                "capture-blind-proven"
            ),
            ("NotRun", "late-delivery-after-end", false)
        );
        // Both flags: the wire error is decisive over the timing fault.
        assert_eq!(
            final_outcome(true, true, empty.verdict, empty.reason),
            ("Fail", "wire-send-error", false)
        );
        // Normal sends, zero deliveries: the blind classification is
        // the only outcome that carries the proof flag.
        let blind = classify(&[start(), down(), set(), end(EDITOR)]);
        assert_eq!(blind.verdict, DragVerdict::FailCaptureBlind);
        assert_eq!(
            final_outcome(false, false, blind.verdict, blind.reason),
            ("Fail", "capture-blind-proven", true)
        );
        assert_eq!(
            final_outcome(
                false,
                false,
                DragVerdict::Pass,
                "drag-continued-and-released"
            ),
            ("Pass", "drag-continued-and-released", false)
        );
        assert_eq!(
            final_outcome(false, false, DragVerdict::FailDelivery, "partial-delivery"),
            ("Fail", "partial-delivery", false)
        );
        assert_eq!(
            final_outcome(false, false, empty.verdict, empty.reason),
            ("NotRun", empty.reason, false)
        );
    }

    /// One mouse-message journal line in the CLAP dialect (numeric
    /// message id, numeric wp/lp). Same defined-truncation packing as
    /// [`mouse_line`].
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn clap_mouse_line(
        seq: u64,
        attempt: u32,
        msg_id: u32,
        x: i32,
        y: i32,
        wp: u32,
    ) -> RawJournalLine {
        let lp = (u32::from(y as u16) << 16) | u32::from(x as u16);
        RawJournalLine::Record(serde_json::json!({
            "seq": seq,
            "hwnd": EDITOR,
            "attempt": attempt,
            "msg": msg_id,
            "wp": wp,
            "lp": lp,
            "capture": EDITOR,
            "journal_fault": false,
        }))
    }

    /// A known drag record with an incomplete payload is not noise. In
    /// particular, dropping an early capture change can manufacture a Pass.
    #[test]
    fn incomplete_drag_records_do_not_disappear_in_a_passing_bound_trace() {
        let attempt = 7;
        let identity = CaptureIdentity {
            hwnd: EDITOR,
            pid: 3,
            tid: 4,
            generation: 5,
        };
        for clap in [false, true] {
            let mouse = |seq, name, id, x, y, wp| {
                if clap {
                    clap_mouse_line(seq, attempt, id, x, y, wp)
                } else {
                    mouse_line(seq, attempt, name, x, y, wp)
                }
            };
            let mut lines = interval_lines(
                attempt,
                EDITOR,
                &[
                    (1, "start", 0),
                    (3, "set", EDITOR),
                    (7, "release", 0),
                    (8, "end", 0),
                ],
            );
            if clap {
                for (i, event) in [(1, "set"), (2, "release")] {
                    let RawJournalLine::Record(row) = &mut lines[i] else {
                        unreachable!()
                    };
                    row.as_object_mut().unwrap().remove("msg");
                    row.as_object_mut().unwrap().remove("event");
                    row["capture_event"] = event.into();
                }
            }
            lines.insert(1, mouse(2, "WM_LBUTTONDOWN", 0x0201, 100, 146, 1));
            lines.insert(3, mouse(4, "WM_SETFOCUS", 0x0007, 0, 0, 0));
            lines.insert(4, mouse(5, "WM_MOUSEMOVE", 0x0200, OUTSIDE.0, OUTSIDE.1, 1));
            lines.insert(5, mouse(6, "WM_LBUTTONUP", 0x0202, OUTSIDE.0, OUTSIDE.1, 0));
            if let RawJournalLine::Record(down) = &mut lines[1] {
                down["capture"] = 0.into();
            }
            for line in &mut lines {
                let RawJournalLine::Record(row) = line else {
                    unreachable!()
                };
                row["capture_pid"] = identity.pid.into();
                row["capture_tid"] = identity.tid.into();
                row["capture_generation"] = identity.generation.into();
                row["journal_fault"] = false.into();
            }
            let bound =
                |lines: &[RawJournalLine]| validate_bound_interval(lines, attempt, identity);
            assert_eq!(
                classify(&bound(&lines).unwrap().0).verdict,
                DragVerdict::Pass
            );
            for (name, id) in [
                ("WM_CAPTURECHANGED", 0x0215),
                ("WM_LBUTTONDOWN", 0x0201),
                ("WM_MOUSEMOVE", 0x0200),
                ("WM_LBUTTONUP", 0x0202),
            ] {
                let mut protocol = lines.clone();
                let RawJournalLine::Record(row) = &mut protocol[3] else {
                    unreachable!()
                };
                row["msg"] = if clap { id.into() } else { name.into() };
                assert_ne!(
                    classify(&bound(&protocol).unwrap().0).verdict,
                    DragVerdict::Pass
                );
                for field in ["wp", "lp"] {
                    let mut incomplete = protocol.clone();
                    let RawJournalLine::Record(row) = &mut incomplete[3] else {
                        unreachable!()
                    };
                    row.as_object_mut().unwrap().remove(field);
                    assert_eq!(
                        bound(&incomplete),
                        Err(IntervalFault::JournalCorrupt),
                        "clap={clap} {name} missing {field}"
                    );
                }
            }
        }
    }

    /// Inside the snapshot boundary every post-end move/up carrying the
    /// attempt id is a late delivery — coordinates and button state are
    /// irrelevant, because a late, mis-delivered record still
    /// invalidates the interval timing. Excluding wrong-coordinate
    /// records here is exactly the false-clean hole the boundary
    /// discipline exists to close.
    #[test]
    fn late_delivery_scan_table() {
        let attempt = 7;
        let base = interval_lines(
            attempt,
            EDITOR,
            &[(10, "start", 0), (11, "set", EDITOR), (12, "end", EDITOR)],
        );
        let scan = |lines: &[RawJournalLine]| late_delivery_after_end(lines, attempt);

        // Every post-end same-attempt move/up counts, whatever its
        // coordinates or button state — center, wrong, outside, or
        // modifier-stamped.
        for (name, msg, x, y, wp) in [
            ("move-at-editor-center", "WM_MOUSEMOVE", 195, 147, 0x000c),
            ("move-wrong-coordinates", "WM_MOUSEMOVE", 1, 1, 1),
            (
                "move-button-released",
                "WM_MOUSEMOVE",
                OUTSIDE.0,
                OUTSIDE.1,
                0,
            ),
            ("up-wrong-coordinates", "WM_LBUTTONUP", 999, 999, 0),
            ("up-button-held", "WM_LBUTTONUP", OUTSIDE.0, OUTSIDE.1, 1),
        ] {
            let mut lines = base.clone();
            lines.push(mouse_line(13, attempt, msg, x, y, wp));
            assert!(scan(&lines), "case {name}");
        }
        // The CLAP numeric dialect counts identically: 0x0200 move and
        // 0x0202 up.
        let mut clap_move = base.clone();
        clap_move.push(clap_mouse_line(13, attempt, 0x0200, 195, 147, 0x000c));
        assert!(scan(&clap_move));
        let mut clap_up = base.clone();
        clap_up.push(clap_mouse_line(13, attempt, 0x0202, 1, 1, 0));
        assert!(scan(&clap_up));

        // Messages that are not move/up never count, even post-end with
        // the same attempt.
        let mut wheel = base.clone();
        wheel.push(mouse_line(
            13,
            attempt,
            "WM_MOUSEWHEEL",
            195,
            147,
            0x0078_0000,
        ));
        assert!(!scan(&wheel));
        let mut clap_wheel = base.clone();
        clap_wheel.push(clap_mouse_line(13, attempt, 0x020A, 195, 147, 0x0078_0000));
        assert!(!scan(&clap_wheel));

        // A foreign attempt's move is not this measurement's delivery.
        let mut foreign = base.clone();
        foreign.push(mouse_line(13, 999, "WM_MOUSEMOVE", OUTSIDE.0, OUTSIDE.1, 1));
        assert!(!scan(&foreign));

        // A corrupt line after the end marker is indistinguishable from
        // a late delivery — the proof is impossible.
        let mut corrupt = base.clone();
        corrupt.push(RawJournalLine::Corrupt);
        assert!(scan(&corrupt));

        // Deliveries before the end marker are the interval's business,
        // never the late scan's.
        let mut in_interval = base.clone();
        in_interval.insert(
            2,
            mouse_line(11, attempt, "WM_MOUSEMOVE", OUTSIDE.0, OUTSIDE.1, 1),
        );
        assert!(!scan(&in_interval));

        // No end marker at all: nothing is late, the interval itself is
        // unconfirmed.
        let no_end = interval_lines(attempt, EDITOR, &[(10, "start", 0), (11, "set", EDITOR)]);
        assert!(!scan(&no_end));
    }

    /// A wrong-coordinate move or up trickling in after the end marker
    /// must void the capture-blind proof: the timing is invalid, the
    /// outcome is `NotRun`, and `capture_blind_proven` is false.
    #[test]
    fn wrong_coordinate_late_delivery_voids_proof() {
        let attempt = 7;
        for (name, msg) in [("move", "WM_MOUSEMOVE"), ("up", "WM_LBUTTONUP")] {
            let mut lines = interval_lines(
                attempt,
                EDITOR,
                &[(10, "start", 0), (12, "set", EDITOR), (13, "end", EDITOR)],
            );
            lines.insert(1, mouse_line(11, attempt, "WM_LBUTTONDOWN", 100, 146, 1));
            // The late record lands nowhere near the outside point —
            // exactly the shape a coordinate-filtering scan would miss.
            lines.push(mouse_line(14, attempt, msg, 2, 250, 0));
            let (trace, _meta) = validate_capture_interval(&lines, attempt, EDITOR).unwrap();
            let classification = classify(&trace);
            assert_eq!(classification.verdict, DragVerdict::FailCaptureBlind);
            let late = late_delivery_after_end(&lines, attempt);
            assert!(late, "case {name}");
            assert_eq!(
                final_outcome(false, late, classification.verdict, classification.reason),
                ("NotRun", "late-delivery-after-end", false),
                "case {name}"
            );
        }
    }

    /// Subsequent operations are outside the snapshot boundary, so
    /// their traffic is irrelevant to the measurement even though the
    /// fixture keeps stamping the same attempt id — the exact shape the
    /// saved fix3 logs carry. The scan input is the snapshot prefix;
    /// anything journaled after it does not exist for the measurement.
    /// The contrast case pins why the boundary is structural: were the
    /// subsequent move inside the window, it would invalidate the
    /// timing regardless of its center-point coordinates.
    #[test]
    fn subsequent_operations_outside_snapshot_do_not_mix() {
        let attempt = 7;
        let mut file = interval_lines(
            attempt,
            EDITOR,
            &[(10, "start", 0), (12, "set", EDITOR), (13, "end", EDITOR)],
        );
        file.insert(1, mouse_line(11, attempt, "WM_LBUTTONDOWN", 100, 146, 1));
        let snapshot_len = file.len();
        // The probes that follow the capture test: a wheel and the
        // modifiers-probe move at the editor center, same attempt id.
        file.push(mouse_line(
            14,
            attempt,
            "WM_MOUSEWHEEL",
            195,
            147,
            0x0078_0000,
        ));
        file.push(mouse_line(15, attempt, "WM_MOUSEMOVE", 195, 147, 0x000c));

        // The measurement sees only the snapshot prefix.
        let window = &file[..snapshot_len];
        let (trace, meta) = validate_capture_interval(window, attempt, EDITOR).unwrap();
        assert_eq!(meta.end_seq, 13);
        assert_eq!(meta.records, 4);
        let classification = classify(&trace);
        assert_eq!(classification.verdict, DragVerdict::FailCaptureBlind);
        assert_eq!(classification.raw_moves, 0);
        assert_eq!(classification.raw_ups, 0);
        assert!(!late_delivery_after_end(window, attempt));
        assert_eq!(
            final_outcome(false, false, classification.verdict, classification.reason),
            ("Fail", "capture-blind-proven", true)
        );

        // Contrast: the same center-point move inside the boundary
        // would void the proof — coordinates are never the discipline.
        let late = late_delivery_after_end(&file, attempt);
        assert!(late);
        assert_eq!(
            final_outcome(false, late, classification.verdict, classification.reason),
            ("NotRun", "late-delivery-after-end", false)
        );
    }
}
