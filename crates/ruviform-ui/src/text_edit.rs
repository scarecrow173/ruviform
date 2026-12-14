//! Non-RT UTF-8 draft state. Selections use byte offsets, not glyphs,
//! graphemes or UTF-16 code units. Composition belongs to the renderer.
use crate::behavior::{CommandReceipt, ReceiptStatus};
use crate::view::{A11ySpec, ComponentKey, ComponentVisualState};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// A single-writer projection; revisions are scoped to a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextAreaSpec {
    /// Stable component key.
    pub key: ComponentKey,
    /// Nonempty document identity.
    pub document_id: String,
    /// Version supplied by the consumer.
    pub revision: u64,
    /// Authoritative UTF-8 without normalization.
    pub text: String,
    /// Disallow changes, not selection.
    pub read_only: bool,
    /// Command destination.
    pub target: String,
    /// Explicit commit operation.
    pub action: String,
    /// Accessible fallback name.
    pub label: String,
    /// Semantic overrides.
    pub a11y: A11ySpec,
    /// Error decoration.
    #[serde(default)]
    pub visual: ComponentVisualState,
    /// Maximum content bytes.
    pub max_bytes: usize,
    /// Budget for reversible diffs, including record overhead.
    pub history_bytes: usize,
}

/// Direction is significant even when the selected text is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextSelection {
    /// Fixed UTF-8 byte endpoint.
    pub anchor: usize,
    /// Active UTF-8 byte endpoint.
    pub head: usize,
}
impl TextSelection {
    /// A collapsed caret.
    #[must_use]
    pub const fn caret(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }
    /// The selected half-open interval in forward order.
    #[must_use]
    pub fn range(self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// Only explicit commit may emit a command.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditOp {
    /// Move or extend selection.
    Select(TextSelection),
    /// Replace the selected bytes and collapse at the insertion end.
    ReplaceSelection(String),
    /// Replace a checked byte range in one undoable operation, preserving
    /// the selection that preceded the replacement (e.g. IME commit).
    ReplaceRange(TextSelection, String),
    /// Restore the previous edit and its selection.
    Undo,
    /// Reapply an undone edit.
    Redo,
    /// Submit the draft unless unchanged or already pending.
    Commit,
    /// Discard local edits and reload the latest projection.
    Reload,
}

/// Progress of a local edit, independent of the transport's receipt phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DraftPhase {
    /// Matches the confirmed base revision.
    Clean,
    /// Local changes can be submitted.
    Dirty,
    /// Waiting for both an applied receipt and a matching projection.
    Pending,
    /// A newer, divergent projection requires explicit reload.
    Conflict,
}
#[derive(Debug)]
struct Change {
    start: usize,
    removed: String,
    inserted: String,
    before: TextSelection,
    after: TextSelection,
}
impl Change {
    fn cost(&self) -> Option<usize> {
        size_of::<Self>()
            .checked_add(self.removed.len())?
            .checked_add(self.inserted.len())
    }
}
#[derive(Debug)]
struct Pending {
    id: String,
    applied: bool,
    projected: bool,
}

/// A versioned editor. The latest authoritative text is retained separately
/// while an acknowledgement is outstanding or a conflict is being resolved.
#[derive(Debug)]
pub struct TextDraft {
    document_id: String,
    revision: u64,
    base: String,
    latest: Option<(u64, String)>,
    text: String,
    selection: TextSelection,
    read_only: bool,
    max_bytes: usize,
    budget: usize,
    history: VecDeque<Change>,
    bytes: usize,
    cursor: usize,
    pending: Option<Pending>,
    conflict: bool,
}

impl TextDraft {
    pub(crate) fn new(s: &TextAreaSpec) -> Self {
        Self {
            document_id: s.document_id.clone(),
            revision: s.revision,
            base: s.text.clone(),
            latest: None,
            text: s.text.clone(),
            selection: TextSelection::default(),
            read_only: s.read_only,
            max_bytes: s.max_bytes,
            budget: s.history_bytes,
            history: VecDeque::new(),
            bytes: 0,
            cursor: 0,
            pending: None,
            conflict: false,
        }
    }
    /// Text to display; never includes unconfirmed IME text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Document identity.
    #[must_use]
    pub fn document_id(&self) -> &str {
        &self.document_id
    }
    /// Base revision used for commit comparisons.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
    /// Directional byte selection.
    #[must_use]
    pub const fn selection(&self) -> TextSelection {
        self.selection
    }
    /// Maximum draft length in bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }
    /// Whether editing is currently permitted.
    #[must_use]
    pub fn editable(&self) -> bool {
        !self.read_only && self.pending.is_none() && !self.conflict
    }
    /// Current draft lifecycle.
    #[must_use]
    pub fn phase(&self) -> DraftPhase {
        if self.conflict {
            DraftPhase::Conflict
        } else if self.pending.is_some() {
            DraftPhase::Pending
        } else if self.text == self.base {
            DraftPhase::Clean
        } else {
            DraftPhase::Dirty
        }
    }

    pub(crate) fn validate_projection(&self, s: &TextAreaSpec) -> Result<(), &'static str> {
        if self.document_id != s.document_id {
            return Ok(());
        }
        let (rev, text) = self
            .latest
            .as_ref()
            .map_or((self.revision, &self.base), |(n, t)| (*n, t));
        if s.revision < rev || (s.revision == rev && &s.text != text) {
            return Err("stale or conflicting document revision");
        }
        if (self.phase() != DraftPhase::Clean || s.revision == rev) && self.text.len() > s.max_bytes
        {
            return Err("draft exceeds new byte limit");
        }
        Ok(())
    }

    pub(crate) fn project(&mut self, s: &TextAreaSpec) {
        self.read_only = s.read_only;
        if self.max_bytes != s.max_bytes {
            self.clear_history();
        }
        self.max_bytes = s.max_bytes;
        self.budget = s.history_bytes;
        self.trim_history();
        if s.revision == self.revision
            || self
                .latest
                .as_ref()
                .is_some_and(|(rev, _)| s.revision == *rev)
        {
            return;
        }
        self.latest = Some((s.revision, s.text.clone()));
        if self.phase() == DraftPhase::Clean {
            self.reload();
        } else if let Some(p) = &mut self.pending
            && self.text == s.text
        {
            p.projected = true;
            self.promote();
        } else {
            self.pending = None;
            self.conflict = true;
        }
    }

    fn reload(&mut self) {
        if let Some((rev, text)) = self.latest.take() {
            self.base = text;
            self.revision = rev;
        }
        self.text.clone_from(&self.base);
        self.selection = TextSelection::default();
        self.conflict = false;
        self.clear_history();
    }

    pub(crate) fn is_pending(&self, id: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| p.id == id)
    }
    pub(crate) fn abandon(&mut self) {
        self.pending = None;
    }

    pub(crate) fn dispatched(&mut self, id: String) {
        self.pending = Some(Pending {
            id,
            applied: false,
            projected: self.latest.as_ref().is_some_and(|(_, t)| t == &self.text),
        });
    }

    pub(crate) fn receipt(&mut self, r: &CommandReceipt) {
        let Some(p) = &mut self.pending else {
            return;
        };
        if r.command_id != p.id {
            return;
        }
        match r.status {
            ReceiptStatus::Applied => {
                p.applied = true;
                self.promote();
            }
            ReceiptStatus::Rejected | ReceiptStatus::Unsupported => self.pending = None,
            ReceiptStatus::Accepted | ReceiptStatus::Queued => {}
        }
    }
    fn promote(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.applied && p.projected)
            && let Some((rev, text)) = self.latest.take()
        {
            self.revision = rev;
            self.base = text;
            self.pending = None;
        }
    }

    fn clear_history(&mut self) {
        self.history = VecDeque::new();
        self.bytes = 0;
        self.cursor = 0;
    }
    fn trim_history(&mut self) {
        while self.bytes > self.budget {
            // Removing an unapplied predecessor would break every later redo.
            if self.cursor == 0 {
                self.clear_history();
                return;
            }
            if let Some(old) = self.history.pop_front() {
                self.bytes -= old.cost().unwrap_or(0);
                self.cursor -= 1;
            } else {
                break;
            }
        }
    }
    fn record(&mut self, c: Change) {
        while self.history.len() > self.cursor {
            if let Some(old) = self.history.pop_back() {
                self.bytes -= old.cost().unwrap_or(0);
            }
        }
        let Some(total) = c
            .cost()
            .filter(|n| *n <= self.budget)
            .and_then(|n| self.bytes.checked_add(n))
        else {
            self.clear_history();
            return;
        };
        self.bytes = total;
        self.history.push_back(c);
        self.cursor += 1;
        self.trim_history();
    }

    fn replace(&mut self, selection: TextSelection, value: &str) -> Result<(), &'static str> {
        if !self.text.is_char_boundary(selection.anchor)
            || !self.text.is_char_boundary(selection.head)
        {
            return Err("invalid UTF-8 replacement");
        }
        let r = selection.range();
        let remaining = self.text.len() - r.len();
        if remaining
            .checked_add(value.len())
            .is_none_or(|n| n > self.max_bytes)
        {
            return Err("text byte limit exceeded");
        }
        let after = TextSelection::caret(r.start + value.len());
        if &self.text[r.clone()] != value {
            let change = Change {
                start: r.start,
                removed: self.text[r.clone()].to_owned(),
                inserted: value.to_owned(),
                before: self.selection,
                after,
            };
            self.text.replace_range(r, value);
            self.record(change);
        }
        self.selection = after;
        Ok(())
    }

    pub(crate) fn edit(&mut self, op: EditOp) -> Result<bool, &'static str> {
        if self.pending.is_some() {
            return if matches!(op, EditOp::Commit) {
                Ok(false)
            } else {
                Err("commit pending")
            };
        }
        match op {
            EditOp::Reload => self.reload(),
            EditOp::Select(s) => {
                if !self.text.is_char_boundary(s.anchor) || !self.text.is_char_boundary(s.head) {
                    return Err("invalid UTF-8 selection");
                }
                self.selection = s;
            }
            _ if !self.editable() => return Err("read-only or conflicting draft"),
            EditOp::ReplaceSelection(value) => self.replace(self.selection, &value)?,
            EditOp::ReplaceRange(selection, value) => self.replace(selection, &value)?,
            EditOp::Undo if self.cursor > 0 => {
                self.cursor -= 1;
                let c = &self.history[self.cursor];
                self.text
                    .replace_range(c.start..c.start + c.inserted.len(), &c.removed);
                self.selection = c.before;
            }
            EditOp::Redo if self.cursor < self.history.len() => {
                let c = &self.history[self.cursor];
                self.text
                    .replace_range(c.start..c.start + c.removed.len(), &c.inserted);
                self.selection = c.after;
                self.cursor += 1;
            }
            EditOp::Commit => return Ok(self.phase() == DraftPhase::Dirty),
            EditOp::Undo | EditOp::Redo => {}
        }
        Ok(false)
    }
}
