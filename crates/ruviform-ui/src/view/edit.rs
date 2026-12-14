//! Text areas are keyed by their canonical component, never by a tab alias.
use super::{ComponentKey, ComponentSpec, ViewError, ViewHost, invalid_input};
use crate::text_edit::{EditOp, TextDraft};
use std::collections::HashSet;

impl ViewHost {
    /// Read a draft without projecting its contents onto the IPC or a11y surface.
    #[must_use]
    pub fn text_draft(&self, key: &ComponentKey) -> Option<&TextDraft> {
        self.drafts.get(key)
    }

    pub(super) fn check_text_projections(
        &self,
        flat: &[(&ComponentKey, &ComponentSpec)],
    ) -> Result<(), ViewError> {
        for (key, node) in flat {
            if let ComponentSpec::TextArea(s) = node
                && *key == &s.key
                && let Some(d) = self.drafts.get(*key)
            {
                d.validate_projection(s)
                    .map_err(|message| ViewError::InvalidSpec {
                        detail: format!("{}: {message}", s.key),
                    })?;
            }
        }
        Ok(())
    }

    pub(super) fn sync_drafts(&mut self, flat: &[(&ComponentKey, &ComponentSpec)]) {
        let mut keep = HashSet::new();
        for (key, node) in flat {
            let ComponentSpec::TextArea(s) = node else {
                continue;
            };
            if *key != &s.key {
                continue;
            }
            keep.insert(*key);
            if let Some(d) = self.drafts.get_mut(*key)
                && d.document_id() == s.document_id
            {
                d.project(s);
            } else {
                // A replacement document may reuse the component key, but
                // cannot receive a reply for the previous one.
                if let Some(binding) = self.bindings.get_mut(&s.key.0) {
                    self.command_index.retain(|id, owner| {
                        if owner == &s.key.0 {
                            binding.expire_command(id);
                            false
                        } else {
                            true
                        }
                    });
                }
                self.drafts.insert(s.key.clone(), TextDraft::new(s));
            }
        }
        self.drafts.retain(|key, _| keep.contains(key));
    }

    /// Apply an edit within this host's attachment. External callers must
    /// additionally pin the attach epoch and document identity at dispatch.
    /// Only a changed, explicitly committed draft emits an action.
    ///
    /// # Errors
    /// Reject stale generations, revisions, unattached views, wrong targets
    /// and invalid edits without partially mutating the draft.
    pub fn edit_text(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        base_revision: u64,
        op: EditOp,
    ) -> Result<(), ViewError> {
        self.check_gen(generation)?;
        if self.text_detached {
            return Err(invalid_input(key, "detached text owner"));
        }
        let m = self
            .mounted
            .get(key)
            .ok_or_else(|| ViewError::UnknownComponent { key: key.clone() })?;
        let ComponentSpec::TextArea(spec) = &m.spec else {
            return Err(invalid_input(key, "not a text area"));
        };
        let draft = self
            .drafts
            .get_mut(key)
            .ok_or_else(|| invalid_input(key, "not a canonical text owner"))?;
        if draft.revision() != base_revision {
            return Err(invalid_input(key, "stale document revision"));
        }
        if !draft
            .edit(op)
            .map_err(|message| invalid_input(key, message))?
        {
            return Ok(());
        }
        let selection = draft.selection();
        let params = serde_json::json!({
            "document_id":draft.document_id(),"base_revision":base_revision.to_string(),
            "text":draft.text(),"anchor":selection.anchor,"head":selection.head
        });
        let target = spec.target.clone();
        let action = spec.action.clone();
        let intent = self.action_intent(key, target, &action, Some(params));
        let id = self.emit_intent(&key.0, intent);
        if let Some(d) = self.drafts.get_mut(key) {
            d.dispatched(id);
        }
        Ok(())
    }

    /// Expire a missing receipt without losing local edits. A late reply for
    /// the expired command cannot acknowledge a retry.
    pub fn expire_text_commit(&mut self, command_id: &str) -> bool {
        let Some(owner) = self.command_index.get(command_id) else {
            return false;
        };
        let Some(d) = self.drafts.get_mut(&ComponentKey(owner.clone())) else {
            return false;
        };
        if !d.is_pending(command_id) {
            return false;
        }
        d.abandon();
        if let Some(binding) = self.bindings.get_mut(owner) {
            binding.expire_command(&command_id.to_owned());
        }
        self.command_index.remove(command_id);
        true
    }
}
