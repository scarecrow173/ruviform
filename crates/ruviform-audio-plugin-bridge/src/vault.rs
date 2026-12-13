//! `PlanVault` / `ChunkPlanVault` — bounded keep-alives for installed
//! plans so no RT-side apply, reject, eviction or `device_restart`
//! drop can ever run a plan destructor.
//!
//! Every vault holds `Arc` clones only; the `Arc`s it releases are
//! handed to a bounded RT→non-RT retirement channel (the `Producer`
//! half lives here, the `Consumer` half in [`crate::PluginNodeControl`]
//! drains on `drain_reports`) so destructors run on the non-RT side —
//! the same ownership split `ruviform_audio`'s `PlanSwap` uses, built
//! on the raw [`ruviform_rt::channel`] so a full channel can fail
//! closed instead of leaking silently.
//!
//! Transport plans are graph-swap-rate installs: [`PlanVault`] is a
//! hold-forever bounded store — overflow rejects with `false` and the
//! caller retires the rejected `Arc` through [`PlanVault::retire`].
//!
//! Chunk plans install at section rate: [`ChunkPlanVault`] keeps the
//! same bound but evicts the oldest entry when full, so per-section
//! reinstalls cannot exhaust the node lifetime budget. The
//! most-recently installed plan always sits at the back — the node's
//! single active slot — so FIFO eviction can never retire the plan
//! still delivering. Eviction is fail-closed: a saturated retirement
//! channel refuses the install (`false`) and leaves the vault
//! unchanged — a defined, retryable rejection once the non-RT side
//! drains.
//!
//! Channel saturation on the *retire* path itself (a rejected plan
//! that cannot be handed off) falls back to `core::mem::forget` plus
//! a counted overflow — the documented leak-on-saturation policy of
//! `ruviform_rt::Retirer`: dropping on RT is the rejected
//! alternative, so saturation stays observable instead of silent.

use std::sync::Arc;

use ruviform_media_core::{PlanGeneration, TransportPlan};
use ruviform_plugin_core::{ControlChunkPlan, EventKind};
use ruviform_rt::{Producer, TryPushError};

use crate::status::{Counter, NodeStatus};

/// Capacity of the transport-plan retirement channel — bounds plan
/// `Arc`s waiting for the non-RT `drain_reports` between callback
/// bursts.
pub const PLAN_RETIRE_CAPACITY: usize = 64;

/// Capacity of the chunk-plan retirement channel — mirrors
/// [`crate::CHUNK_PLAN_VAULT_CAPACITY`]: one full vault worth of
/// pending evictions between drains.
pub const CHUNK_PLAN_RETIRE_CAPACITY: usize = crate::control::CHUNK_PLAN_VAULT_CAPACITY;

/// Bounded keep-alive for installed plans. `install` clones before the
/// scheduler sees the plan; overflow rejects with `false` (the caller
/// reports `VaultExceeded` and retires the rejected `Arc` through
/// [`Self::retire`] — a defined rejection, not a silent leak or an
/// RT-side drop). Re-installing the identical `Arc` is idempotent and
/// does not consume another slot. A different `Arc` reusing an already
/// retained generation is a contract violation the caller must reject
/// before install: [`Self::for_generation`] would otherwise become
/// ambiguous for chase.
#[derive(Debug)]
pub struct PlanVault {
    plans: Vec<Arc<TransportPlan<EventKind>>>,
    /// RT→non-RT handoff for `Arc`s the RT side must not drop —
    /// `PluginNodeControl` owns the `Consumer` half.
    retire_tx: Producer<Arc<TransportPlan<EventKind>>>,
    /// Shared node status — retirement-channel saturation is counted.
    status: Arc<NodeStatus>,
}

impl PlanVault {
    /// A vault holding at most `capacity` plan refs. `retire_tx` is the
    /// producing end of the plan-retirement channel minted at attach.
    ///
    /// **RT contract:** non-RT — allocates the store.
    #[must_use]
    pub fn new(
        capacity: usize,
        retire_tx: Producer<Arc<TransportPlan<EventKind>>>,
        status: Arc<NodeStatus>,
    ) -> Self {
        Self {
            plans: Vec::with_capacity(capacity),
            retire_tx,
            status,
        }
    }

    /// Keeps `plan` alive for the node's lifetime — `false` when full.
    /// Re-installing an already retained identical `Arc` succeeds
    /// without consuming another slot.
    ///
    /// **RT contract:** RT-suitable — the `ptr_eq` scan and `push`
    /// within `capacity` never re-allocate; the reject path drops only
    /// the *fresh clone* (refcount decrement, never a destructor — some
    /// other ref always exists because the caller just cloned).
    pub fn install(&mut self, plan: Arc<TransportPlan<EventKind>>) -> bool {
        if self.plans.iter().any(|held| Arc::ptr_eq(held, &plan)) {
            return true;
        }
        if self.plans.len() < self.plans.capacity() {
            self.plans.push(plan);
            true
        } else {
            false
        }
    }

    /// Whether `plan` is already retained as the identical `Arc`.
    pub(crate) fn contains_arc(&self, plan: &Arc<TransportPlan<EventKind>>) -> bool {
        self.plans.iter().any(|held| Arc::ptr_eq(held, plan))
    }

    /// Whether a different retained `Arc` already uses `plan`'s
    /// generation. Generation reuse is valid only for the identical
    /// `Arc`; accepting a different plan would make [`Self::for_generation`]
    /// ambiguous because the vault is hold-forever.
    pub(crate) fn generation_conflict(&self, plan: &Arc<TransportPlan<EventKind>>) -> bool {
        self.plans
            .iter()
            .any(|held| held.generation == plan.generation && !Arc::ptr_eq(held, plan))
    }

    /// Finds a vaulted plan by generation. The transport vault is the
    /// bridge-side authoritative keep-alive for every install accepted
    /// into the scheduler, so this lookup lets span chase resolve the
    /// plan that became active inside the current callback without
    /// relying on a callback-head snapshot.
    ///
    /// **RT contract:** RT-suitable — bounded linear scan of at most
    /// the fixed vault capacity, no allocation.
    pub(crate) fn for_generation(
        &self,
        generation: PlanGeneration,
    ) -> Option<&TransportPlan<EventKind>> {
        self.plans
            .iter()
            .find(|plan| plan.generation == generation)
            .map(Arc::as_ref)
    }

    /// Hands a rejected install's `Arc` to the non-RT side so its
    /// destructor runs on the collecting thread, never on RT.
    ///
    /// Channel-full falls back to `core::mem::forget` — the documented
    /// leak-on-saturation policy shared with `ruviform_rt::Retirer`:
    /// dropping on RT is the rejected alternative, so saturation is
    /// counted (`plan_retire_overflows`) instead of silent.
    ///
    /// **RT contract:** RT-suitable — `try_push` is wait-free and
    /// allocation-free; `mem::forget` runs no destructor.
    pub fn retire(&mut self, plan: Arc<TransportPlan<EventKind>>) {
        if let Err(err) = self.retire_tx.try_push(plan) {
            self.status.bump(Counter::PlanRetireOverflow);
            // `Full` hands the `Arc` back inside the error; forgetting
            // the error leaks it either way — never an RT-side drop.
            core::mem::forget(err);
        }
    }

    /// Number of held plans — observability only.
    #[must_use]
    pub fn len(&self) -> usize {
        self.plans.len()
    }

    /// `true` when no plans are held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }
}

/// Bounded keep-alive for installed [`ControlChunkPlan`]s with
/// oldest-first eviction — the same no-RT-destructor rule as
/// [`PlanVault`], plus the defined retention policy the section-rate
/// reinstall pattern needs: [`PlanVault`]'s hold-forever premise
/// assumes graph-swap-rate installs, which chunk plans do not share.
///
/// The vault holds at most `capacity` refs. Installing past the bound
/// evicts the oldest entry through the retirement channel; the
/// most-recently installed plan always sits at the back — the node's
/// single active slot — so FIFO eviction can never retire the plan
/// still delivering. Re-installing an already-vaulted `Arc`
/// (`Arc::ptr_eq`) refreshes its position instead of consuming a
/// second slot.
///
/// Eviction is fail-closed: when the retirement channel is saturated
/// the install is rejected (`false`) and the vault is left unchanged
/// — recoverable once the non-RT side drains, never an RT drop or a
/// silent leak of the accepted plan.
#[derive(Debug)]
pub struct ChunkPlanVault {
    plans: Vec<Arc<ControlChunkPlan>>,
    /// RT→non-RT handoff for evicted `Arc`s — see [`PlanVault`].
    retire_tx: Producer<Arc<ControlChunkPlan>>,
    /// Shared node status — retirement-channel saturation is counted.
    status: Arc<NodeStatus>,
}

impl ChunkPlanVault {
    /// A vault holding at most `capacity` chunk-plan refs — the
    /// retirement-channel contract is [`PlanVault::new`]'s.
    ///
    /// **RT contract:** non-RT — allocates the store.
    #[must_use]
    pub fn new(
        capacity: usize,
        retire_tx: Producer<Arc<ControlChunkPlan>>,
        status: Arc<NodeStatus>,
    ) -> Self {
        Self {
            plans: Vec::with_capacity(capacity),
            retire_tx,
            status,
        }
    }

    /// Keeps `plan` alive — evicting the oldest entry when full.
    /// `false` when there is no safe eviction victim (a lone entry is
    /// the active plan's keep-alive) or the retirement channel is
    /// saturated: defined, retryable rejections.
    ///
    /// **RT contract:** RT-suitable — the `ptr_eq` scan and in-capacity
    /// `Vec` moves never allocate; `try_push` is wait-free.
    pub fn install(&mut self, plan: Arc<ControlChunkPlan>) -> bool {
        if let Some(index) = self.plans.iter().position(|held| Arc::ptr_eq(held, &plan)) {
            // Already vaulted — move to the back so the active
            // slot's entry is never the eviction victim.
            let held = self.plans.remove(index);
            self.plans.push(held);
            return true;
        }
        if self.plans.len() < self.plans.capacity() {
            self.plans.push(plan);
            return true;
        }
        // Eviction needs a victim that is not the active plan's
        // keep-alive: the back entry is always the just-installed
        // (about-to-be-activated) plan, so with a single entry front
        // == back and evicting it would let the non-RT drain free the
        // channel copy before the node's slot swap — leaving the
        // swap's drop as the plan's last ref on the RT thread. An
        // empty vault (capacity 0) has no victim either. Reject:
        // defined and retryable, vault unchanged.
        if self.plans.len() <= 1 {
            return false;
        }
        let evicted = self.plans.remove(0);
        match self.retire_tx.try_push(evicted) {
            Ok(()) => {
                self.plans.push(plan);
                true
            }
            Err(TryPushError::Full(evicted)) => {
                self.plans.insert(0, evicted);
                false
            }
            Err(err) => {
                // `TryPushError` is non-exhaustive: a variant that does
                // not hand `evicted` back cannot restore the slot —
                // forget the error (counted leak) and reject instead of
                // dropping on RT. The vault self-heals with one fewer
                // retained plan.
                self.status.bump(Counter::ChunkPlanRetireOverflow);
                core::mem::forget(err);
                false
            }
        }
    }

    /// [`PlanVault::retire`] for chunk plans — same handoff and
    /// counted leak-on-full policy.
    pub fn retire(&mut self, plan: Arc<ControlChunkPlan>) {
        if let Err(err) = self.retire_tx.try_push(plan) {
            self.status.bump(Counter::ChunkPlanRetireOverflow);
            core::mem::forget(err);
        }
    }

    /// Number of held plans — observability only.
    #[must_use]
    pub fn len(&self) -> usize {
        self.plans.len()
    }

    /// `true` when no plans are held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }
}
