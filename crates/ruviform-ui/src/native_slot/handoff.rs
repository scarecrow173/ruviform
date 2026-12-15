//! Registry transaction for a single, independently recreatable surface.
//! This is not the ordinary Dock move or a claim that GPUI can reparent.
use super::{
    LogicalRect, SlotError, SlotLease, SlotSpec, SlotState, SlotVisibility, SurfaceSlotId,
    SurfaceSlotRegistry,
};
use crate::{DockError, DockTarget, DockWorkspace, MoveReport, MoveToken};
use std::fmt;

/// Distinguishes an unavailable surface path from an invalid dock target.
#[non_exhaustive]
#[derive(Debug)]
pub enum SlotMoveError {
    /// Unsupported capability, invalid lease or preparation failure.
    Slot(SlotError),
    /// Existing workspace transaction refused the move.
    Dock(DockError),
}

impl fmt::Display for SlotMoveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Slot(e) => e.fmt(f),
            Self::Dock(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SlotMoveError {}

/// The new identity and final presentation instructions. During staging
/// the adapter must keep the prepared surface hidden and non-interactive,
/// even if the requested publication visibility is `Visible`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SlotHandoff {
    /// Different identity from the source even if its index is later reused.
    pub slot: SurfaceSlotId,
    /// Lease for the new parent, never an OS handle.
    pub lease: SlotLease,
    /// Destination identity, display geometry and desired visibility.
    pub spec: SlotSpec,
    /// Clip in destination window coordinates; `None` clears the old clip.
    pub clip: Option<LogicalRect>,
}

fn valid(rect: LogicalRect, scale: f64) -> bool {
    rect.width >= 0.
        && rect.height >= 0.
        && [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
            .into_iter()
            .all(|v| (v * scale).is_finite())
}

impl SurfaceSlotRegistry {
    /// Move one ordinary in-process, regenerable surface to a **ready**
    /// destination. This is an adapter-side operation: the caller supplies
    /// both endpoint specs with *effective* backend capabilities, not
    /// user wishes. This does not implicitly enable the generic View path.
    ///
    /// `stage` must prepare a private, inert replacement including its clip
    /// and visibility plan. Return an RAII guard that rolls it back on drop.
    /// Only publish that guard and retire the source native object after
    /// success, in the same UI turn. No native or plugin handles cross this
    /// boundary. Neither reparenting in place nor out-of-process moves are
    /// inferred from basic parent attachment. Unsupported adapters must
    /// refuse this path.
    ///
    /// # Errors
    /// The original owner and lease survive all refusals. Failed staging
    /// revokes the provisional lease; aborted ids cannot be reused as live
    /// identities. Destruction of a published surface uses the usual ledger.
    ///
    /// **RT contract:** UI thread only.
    pub fn recreate_docked<T>(
        &mut self,
        workspace: &mut DockWorkspace,
        source: SlotLease,
        target: DockTarget,
        spec: SlotSpec,
        clip: Option<LogicalRect>,
        stage: impl FnOnce(SlotHandoff) -> Result<T, SlotError>,
    ) -> Result<(MoveReport, SlotHandoff, T), SlotMoveError> {
        use SlotMoveError::{Dock, Slot};
        let old = self.validate_lease(source).map_err(Slot)?.slot;
        self.check_handoff(workspace, old, target, spec, clip)
            .map_err(Slot)?;
        let old_index = self.index_of(old).map_err(Slot)?;
        let token = workspace.begin_move(spec.view, target).map_err(Dock)?;
        let mut guard = Rollback {
            ledger: self,
            workspace,
            token,
            temporary: None,
            committed: false,
        };
        let slot = guard
            .ledger
            .declare_slot(SlotSpec {
                visibility: SlotVisibility::Hidden,
                ..spec
            })
            .map_err(Slot)?;
        guard.temporary = Some(slot);
        let lease = guard.ledger.lease_parent(slot).map_err(Slot)?;
        let handoff = SlotHandoff {
            slot,
            lease,
            spec,
            clip,
        };
        let staged = stage(handoff).map_err(Slot)?;
        // No code can access either mutably borrowed ledger during staging.
        // All fallible preparation precedes the single ownership transition.
        guard
            .ledger
            .set_visibility(slot, spec.visibility)
            .map_err(Slot)?;
        let report = guard.workspace.commit_move(token).map_err(Dock)?;
        guard.ledger.retire(old_index);
        guard.committed = true;
        Ok((report, handoff, staged))
    }

    fn check_handoff(
        &self,
        workspace: &DockWorkspace,
        old: SurfaceSlotId,
        target: DockTarget,
        spec: SlotSpec,
        clip: Option<LogicalRect>,
    ) -> Result<(), SlotError> {
        let record = self.record(old).ok_or(SlotError::UnknownSlot)?;
        if record.busy {
            return Err(SlotError::SlotBusy);
        }
        let source = record.spec;
        if source.view != spec.view
            || source.window == spec.window
            || spec.window != target.window()
            || workspace.owner_of(spec.view) != Some(source.window)
            || !spec.geometry.scale_factor.is_finite()
            || spec.geometry.scale_factor <= 0.
            || !valid(spec.geometry.rect, spec.geometry.scale_factor)
            || clip.is_some_and(|r| !valid(r, spec.geometry.scale_factor))
        {
            return Err(SlotError::InvalidValue);
        }
        if self
            .slots
            .iter()
            .any(|r| r.id != old && r.state != SlotState::Released && r.spec.view == spec.view)
            || [source.capabilities, spec.capabilities].iter().any(|cap| {
                !cap.attach_parent.supported()
                    || !cap.cross_window_move.supported()
                    || !cap.hide_show.supported()
                    || !cap.clip.supported()
            })
        {
            return Err(SlotError::Unsupported);
        }
        Ok(())
    }
}

// An error or an unwind cannot leave the view locked or a usable private
// slot behind. The original lease is not touched until the ownership swap.
struct Rollback<'a> {
    ledger: &'a mut SurfaceSlotRegistry,
    workspace: &'a mut DockWorkspace,
    token: MoveToken,
    temporary: Option<SurfaceSlotId>,
    committed: bool,
}

impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(slot) = self.temporary {
                let _ = self.ledger.release_slot(slot);
            }
            let _ = self.workspace.abort_move(self.token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SlotCapabilities, SlotGeometry, Support, ViewInstanceId, WindowId};

    #[test]
    fn exhausted_registry_never_aliases_an_old_lease() {
        let mut ledger = SurfaceSlotRegistry::new();
        let id = ledger
            .declare_slot(SlotSpec {
                window: WindowId::new(1).unwrap(),
                view: ViewInstanceId::new(1).unwrap(),
                geometry: SlotGeometry {
                    rect: LogicalRect {
                        x: 0.,
                        y: 0.,
                        width: 2.,
                        height: 2.,
                    },
                    scale_factor: 1.,
                },
                visibility: SlotVisibility::Hidden,
                capabilities: SlotCapabilities {
                    attach_parent: Support::Supported,
                    ..SlotCapabilities::default()
                },
            })
            .unwrap();
        let first = ledger.lease_parent(id).unwrap();
        ledger.release_lease(first).unwrap();
        ledger.next_lease_seq = u32::MAX;
        assert_eq!(ledger.lease_parent(id), Err(SlotError::InvalidValue));
        assert_eq!(ledger.state(id), Some(SlotState::Declared));
        assert_eq!(ledger.validate_lease(first), Err(SlotError::LeaseRevoked));
    }
}
