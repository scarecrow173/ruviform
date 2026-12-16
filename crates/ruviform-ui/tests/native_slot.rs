//! Headless contract tests for `ruviform_ui::native_slot`
//! (`SurfaceSlotRegistry` / `SlotLease` / `NativeSurfaceSlot`).
//!
//! These pin the *driver-neutral* slot/lease contract — mint, validate,
//! revoke, stale generation, busy, teardown, event drain. They are
//! **not** evidence of a real Dock PASS: no GPUI window, OS parent or
//! plugin participates. Real-machine outcomes stay `NotRun`/`Blocked`
//! until an RF386 GPUI fixture and real plugin binaries exist.

use ruviform_ui::native_slot::{
    LeaseInfo, LogicalRect, SlotCapabilities, SlotError, SlotEvent, SlotGeometry, SlotSpec,
    SlotState, SlotVisibility, Support, SurfaceSlotRegistry,
};
use ruviform_ui::{ViewInstanceId, WindowId};

fn window() -> WindowId {
    WindowId::new(1).expect("nonzero")
}

fn view() -> ViewInstanceId {
    ViewInstanceId::new(10).expect("nonzero")
}

fn geometry() -> SlotGeometry {
    SlotGeometry {
        rect: LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        },
        scale_factor: 1.0,
    }
}

fn spec() -> SlotSpec {
    spec_with(SlotCapabilities {
        attach_parent: Support::Supported,
        hide_show: Support::Supported,
        clip: Support::Supported,
        ..SlotCapabilities::default()
    })
}

fn spec_with(capabilities: SlotCapabilities) -> SlotSpec {
    SlotSpec {
        window: window(),
        view: view(),
        geometry: geometry(),
        visibility: SlotVisibility::Visible,
        capabilities,
    }
}

#[test]
fn declare_slot_returns_declared_live_id() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).expect("declare");
    assert_eq!(registry.state(slot), Some(SlotState::Declared));
    assert_eq!(registry.spec(slot).expect("spec").view, view());
    assert!(
        registry
            .capabilities(slot)
            .expect("caps")
            .attach_parent
            .supported()
    );
}

#[test]
fn declare_rejects_non_finite_geometry() {
    let mut registry = SurfaceSlotRegistry::new();
    let mut bad = spec();
    bad.geometry.rect.width = f64::NAN;
    assert_eq!(registry.declare_slot(bad), Err(SlotError::InvalidValue));
    let mut bad = spec();
    bad.geometry.rect.width = -1.0;
    assert_eq!(registry.declare_slot(bad), Err(SlotError::InvalidValue));
    let mut bad = spec();
    bad.geometry.scale_factor = 0.0;
    assert_eq!(registry.declare_slot(bad), Err(SlotError::InvalidValue));
}

#[test]
fn lease_parent_validates_and_one_live_per_slot() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    let lease = registry.lease_parent(slot).expect("lease");
    assert_eq!(registry.state(slot), Some(SlotState::Leased));
    assert_eq!(
        registry.validate_lease(lease).expect("valid"),
        LeaseInfo { slot, seq: 0 }
    );
    // A second lease while the first is live is refused.
    assert_eq!(registry.lease_parent(slot), Err(SlotError::LeaseBusy));
}

#[test]
fn released_lease_is_revoked_and_releasable() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    let lease = registry.lease_parent(slot).unwrap();
    registry.release_lease(lease).expect("release");
    // Old lease is now revoked.
    assert_eq!(registry.validate_lease(lease), Err(SlotError::LeaseRevoked));
    // A fresh lease is mintable and carries a new sequence.
    let lease2 = registry.lease_parent(slot).expect("re-lease");
    assert_eq!(lease2.seq(), 1);
    assert!(registry.validate_lease(lease2).is_ok());
    // Mint/revoke transitions are observable: Declared + Leased on
    // mint, LeaseRevoked on release, Leased on re-mint.
    assert_eq!(
        registry.drain_events(),
        vec![
            SlotEvent::Declared { slot },
            SlotEvent::Leased { slot },
            SlotEvent::LeaseRevoked { slot },
            SlotEvent::Leased { slot },
        ]
    );
}

#[test]
fn unknown_and_forged_leases_are_rejected() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    // Unknown index.
    let bogus = ruviform_ui::native_slot::SlotLease::encode_parts(99, 0);
    assert_eq!(registry.validate_lease(bogus), Err(SlotError::UnknownSlot));
    // A seq never minted by this registry — a forged token.
    let forged = ruviform_ui::native_slot::SlotLease::encode_parts(slot.index(), 42);
    assert_eq!(
        registry.validate_lease(forged),
        Err(SlotError::InvalidLease)
    );
    // A minted seq on the wrong slot is not live there — issued once,
    // now dead → revoked, never a fake success.
    let live = registry.lease_parent(slot).expect("lease");
    assert!(registry.validate_lease(live).is_ok());
    registry.release_lease(live).unwrap();
    assert_eq!(registry.validate_lease(live), Err(SlotError::LeaseRevoked));
}

#[test]
fn release_slot_revokes_lease_and_destroyed_is_terminal() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    let lease = registry.lease_parent(slot).unwrap();
    registry.drain_events(); // consume Declared + Leased
    registry.release_slot(slot).expect("release");
    assert_eq!(registry.state(slot), Some(SlotState::Released));
    assert_eq!(registry.validate_lease(lease), Err(SlotError::LeaseRevoked));
    assert_eq!(registry.lease_parent(slot), Err(SlotError::Released));
    assert_eq!(
        registry.set_visibility(slot, SlotVisibility::Hidden),
        Err(SlotError::Released)
    );
    assert_eq!(
        registry.drain_events(),
        vec![
            SlotEvent::LeaseRevoked { slot },
            SlotEvent::Destroyed { slot },
        ]
    );
    // `Destroyed` is terminal — releasing again errors, no more events.
    assert_eq!(registry.release_slot(slot), Err(SlotError::Released));
    assert_eq!(registry.drain_events(), Vec::<SlotEvent>::new());
}

#[test]
fn released_slot_index_recycles_with_bumped_generation() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    let index = slot.index();
    let generation = slot.generation();
    registry.release_slot(slot).unwrap();
    let slot2 = registry.declare_slot(spec()).expect("re-declare");
    assert_eq!(slot2.index(), index);
    assert_eq!(slot2.generation(), generation.wrapping_add(1));
    // The old id is now stale; the new id is live.
    assert_eq!(registry.state(slot), None);
    assert_eq!(registry.state(slot2), Some(SlotState::Declared));
    assert_eq!(registry.lease_parent(slot), Err(SlotError::StaleGeneration));
    assert!(registry.lease_parent(slot2).is_ok());
}

#[test]
fn busy_slot_refuses_new_leases_until_cleared() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    registry.mark_busy(slot).expect("busy");
    assert_eq!(registry.lease_parent(slot), Err(SlotError::SlotBusy));
    registry.clear_busy(slot).expect("clear");
    assert!(registry.lease_parent(slot).is_ok());
}

#[test]
fn geometry_and_visibility_changes_emit_events() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry.declare_slot(spec()).unwrap();
    let geo = SlotGeometry {
        rect: LogicalRect {
            x: 10.0,
            y: 20.0,
            width: 640.0,
            height: 480.0,
        },
        scale_factor: 2.0,
    };
    registry.drain_events(); // consume Declared
    registry.set_geometry(slot, geo).expect("geometry");
    registry
        .set_visibility(slot, SlotVisibility::Hidden)
        .expect("hide");
    assert_eq!(
        registry.drain_events(),
        vec![
            SlotEvent::GeometryChanged { slot },
            SlotEvent::VisibilityChanged { slot },
        ]
    );
    let spec = registry.spec(slot).unwrap();
    assert_eq!(spec.geometry, geo);
    assert_eq!(spec.visibility, SlotVisibility::Hidden);
}

#[test]
fn declared_unsupported_capability_is_explicit() {
    let mut registry = SurfaceSlotRegistry::new();
    let slot = registry
        .declare_slot(spec_with(SlotCapabilities::default()))
        .unwrap();
    let caps = registry.capabilities(slot).unwrap();
    // No flags set — nothing is claimed; a driver must refuse ops on
    // these rather than fake success.
    assert!(!caps.attach_parent.supported());
    assert!(!caps.ime.supported());
    assert!(!caps.popup.supported());
    assert!(!caps.clip.supported());
    // Enforcement is real: ops on declared-Unsupported capabilities
    // are explicit refusals, never recorded successes.
    assert_eq!(registry.lease_parent(slot), Err(SlotError::Unsupported));
    assert_eq!(
        registry.set_visibility(slot, SlotVisibility::Hidden),
        Err(SlotError::Unsupported)
    );
    assert_eq!(registry.state(slot), Some(SlotState::Declared));
}

#[test]
fn lease_encode_decode_roundtrips_parts() {
    let lease = ruviform_ui::native_slot::SlotLease::encode_parts(7, 0xBEEF_0003);
    assert_eq!(lease.index(), 7);
    assert_eq!(lease.seq(), 0xBEEF_0003);
    assert_eq!(
        ruviform_ui::native_slot::SlotLease::new(lease.raw()).raw(),
        lease.raw()
    );
}

mod handoff {
    use super::*;
    use ruviform_ui::{
        DockNode, DockTarget, DockTree, DockWorkspace, SlotLease, SurfaceSlotId,
        native_slot::SlotMoveError,
    };

    struct Fixture {
        workspace: DockWorkspace,
        ledger: SurfaceSlotRegistry,
        old: SurfaceSlotId,
        lease: SlotLease,
        target: DockTarget,
        next: SlotSpec,
    }

    impl Fixture {
        fn new(movable: bool) -> Self {
            let mut workspace = DockWorkspace::new();
            let other = WindowId::new(2).unwrap();
            workspace.register_window(window());
            workspace.register_window(other);
            workspace
                .attach_tree(
                    window(),
                    DockTree::new(DockNode::tabs(vec![view()], 0).unwrap()).unwrap(),
                )
                .unwrap();
            let mut ledger = SurfaceSlotRegistry::new();
            let mut spec = spec();
            if movable {
                spec.capabilities.cross_window_move = Support::Supported;
            }
            let old = ledger.declare_slot(spec).unwrap();
            let lease = ledger.lease_parent(old).unwrap();
            spec.window = other;
            spec.geometry.scale_factor = 1.75;
            spec.geometry.rect.x = 22.;
            spec.geometry.rect.width = 120.;
            Self {
                workspace,
                ledger,
                old,
                lease,
                target: DockTarget::Window(other),
                next: spec,
            }
        }

        fn unchanged(&self) {
            assert_eq!(self.workspace.owner_of(view()), Some(window()));
            assert!(!self.workspace.is_transferring(view()));
            assert_eq!(
                self.ledger.validate_lease(self.lease).unwrap().slot,
                self.old
            );
        }

        fn reject(&mut self, spec: SlotSpec, clip: Option<LogicalRect>, want: SlotError) {
            let err = self
                .ledger
                .recreate_docked(
                    &mut self.workspace,
                    self.lease,
                    self.target,
                    spec,
                    clip,
                    |_| -> Result<(), SlotError> { panic!("must not stage") },
                )
                .unwrap_err();
            assert!(matches!(err, SlotMoveError::Slot(actual) if actual == want));
            self.unchanged();
        }
    }

    #[test]
    fn recreates_inert_surface_then_retires_source_without_reparenting() {
        let mut f = Fixture::new(true);
        let clip = Some(LogicalRect {
            width: 90.,
            ..f.next.geometry.rect
        });
        let spec = f.next;
        let (report, next, guard) = f
            .ledger
            .recreate_docked(&mut f.workspace, f.lease, f.target, spec, clip, |stage| {
                assert_eq!(stage.spec, spec);
                assert_eq!(stage.clip, clip);
                assert_ne!(stage.lease, f.lease);
                assert_ne!(stage.slot, f.old);
                Ok((stage.slot, "private"))
            })
            .unwrap();
        assert_eq!(report.from, Some(window()));
        assert_eq!(report.to, spec.window);
        assert_eq!(f.workspace.owner_of(view()), Some(spec.window));
        assert_eq!(guard.0, next.slot);
        assert_eq!(f.ledger.spec(next.slot), Some(&spec));
        assert_eq!(f.ledger.validate_lease(next.lease).unwrap().slot, next.slot);
        assert_eq!(
            f.ledger.validate_lease(f.lease),
            Err(SlotError::LeaseRevoked)
        );
        assert_eq!(
            f.ledger.set_geometry(f.old, geometry()),
            Err(SlotError::Released)
        );
        let recycled = f.ledger.declare_slot(super::spec()).unwrap();
        assert_eq!(recycled.index(), f.old.index());
        assert_ne!(recycled.generation(), f.old.generation());
        assert_eq!(
            f.ledger.set_visibility(f.old, SlotVisibility::Hidden),
            Err(SlotError::StaleGeneration)
        );
    }

    #[test]
    fn refuses_missing_capabilities_bad_binding_or_geometry_before_staging() {
        let mut unsupported = Fixture::new(false);
        let mut target = unsupported.next;
        target.capabilities.cross_window_move = Support::Supported;
        unsupported.reject(target, None, SlotError::Unsupported);
        let mut f = Fixture::new(true);
        for property in 0..4 {
            let mut target = f.next;
            let c = &mut target.capabilities;
            let cap = match property {
                0 => &mut c.attach_parent,
                1 => &mut c.cross_window_move,
                2 => &mut c.hide_show,
                _ => &mut c.clip,
            };
            *cap = Support::Unsupported;
            f.reject(target, None, SlotError::Unsupported);
        }
        f.reject(
            SlotSpec {
                view: ViewInstanceId::new(19).unwrap(),
                ..f.next
            },
            None,
            SlotError::InvalidValue,
        );
        f.reject(
            SlotSpec {
                window: window(),
                ..f.next
            },
            None,
            SlotError::InvalidValue,
        );
        f.reject(
            f.next,
            Some(LogicalRect {
                x: f64::NAN,
                ..geometry().rect
            }),
            SlotError::InvalidValue,
        );
        f.reject(
            SlotSpec {
                geometry: SlotGeometry {
                    scale_factor: f64::MAX,
                    ..geometry()
                },
                ..f.next
            },
            None,
            SlotError::InvalidValue,
        );
        f.ledger.mark_busy(f.old).unwrap();
        f.reject(f.next, None, SlotError::SlotBusy);
        f.ledger.clear_busy(f.old).unwrap();
        f.ledger.declare_slot(spec()).unwrap();
        f.reject(f.next, None, SlotError::Unsupported);
    }

    #[test]
    fn moving_or_mismatched_dock_owner_never_stages() {
        let mut f = Fixture::new(true);
        let token = f.workspace.begin_move(view(), f.target).unwrap();
        let result = f.ledger.recreate_docked(
            &mut f.workspace,
            f.lease,
            f.target,
            f.next,
            None,
            |_| -> Result<(), SlotError> { panic!("must not stage") },
        );
        assert!(matches!(result, Err(SlotMoveError::Dock(_))));
        assert!(f.workspace.is_transferring(view()));
        f.workspace.commit_move(token).unwrap();
        let result = f.ledger.recreate_docked(
            &mut f.workspace,
            f.lease,
            f.target,
            f.next,
            None,
            |_| -> Result<(), SlotError> { panic!("must not stage") },
        );
        assert!(matches!(
            result,
            Err(SlotMoveError::Slot(SlotError::InvalidValue))
        ));
        assert_eq!(f.workspace.owner_of(view()), Some(f.next.window));
        assert_eq!(f.ledger.validate_lease(f.lease).unwrap().slot, f.old);
    }

    #[test]
    fn aborted_lease_is_never_redeemable_and_drop_cleans_up_on_unwind() {
        let mut f = Fixture::new(true);
        let mut provisional = None;
        let result =
            f.ledger
                .recreate_docked(&mut f.workspace, f.lease, f.target, f.next, None, |stage| {
                    provisional = Some(stage);
                    Err::<(), _>(SlotError::Backend)
                });
        assert!(matches!(
            result,
            Err(SlotMoveError::Slot(SlotError::Backend))
        ));
        f.unchanged();
        let provisional = provisional.unwrap();
        assert_eq!(f.ledger.state(provisional.slot), Some(SlotState::Released));
        assert_eq!(
            f.ledger.validate_lease(provisional.lease),
            Err(SlotError::LeaseRevoked)
        );
        let refused = f.ledger.recreate_docked(
            &mut f.workspace,
            provisional.lease,
            f.target,
            f.next,
            None,
            |_| Ok(()),
        );
        assert!(matches!(
            refused,
            Err(SlotMoveError::Slot(SlotError::LeaseRevoked))
        ));
        f.unchanged();
        #[cfg(panic = "unwind")]
        {
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = f.ledger.recreate_docked(
                    &mut f.workspace,
                    f.lease,
                    f.target,
                    f.next,
                    None,
                    |_| -> Result<(), SlotError> { panic!("staging failed") },
                );
            }));
            assert!(failed.is_err());
            f.unchanged();
        }
    }
}

// ---------------------------------------------------------------------
// Issue #1728 — two-phase lease retirement, generation-tagged cleanup.
// ---------------------------------------------------------------------

mod retirement {
    use ruviform_ui::native_slot::{
        LeaseRetirement, LeaseRetirementOutcome, SlotError, SlotEvent, SlotState,
        SurfaceSlotRegistry,
    };

    use super::{spec, view};

    #[test]
    fn begin_retirement_revokes_immediately_and_slot_can_re_lease() {
        let mut registry = SurfaceSlotRegistry::new();
        let slot = registry.declare_slot(spec()).expect("declare");
        let lease = registry.lease_parent(slot).expect("lease");
        registry.drain_events();

        let retirement = registry.begin_lease_retirement(lease).expect("begin");
        assert_eq!(retirement.slot(), slot);
        assert_eq!(retirement.lease(), lease);

        // Logical revocation is immediate: the lease fails validation
        // from this exact point, and the slot is `Declared` again.
        assert_eq!(registry.validate_lease(lease), Err(SlotError::LeaseRevoked));
        assert_eq!(registry.state(slot), Some(SlotState::Declared));
        assert_eq!(registry.lease_retirement(lease), Some(retirement));

        // Event order pins the contract: revoked first, then the
        // retirement-start that carries the generation-checked handle.
        let events = registry.drain_events();
        let revoked = events
            .iter()
            .position(|e| matches!(e, SlotEvent::LeaseRevoked { slot: s } if *s == slot));
        let started = events
            .iter()
            .position(|e| matches!(e, SlotEvent::LeaseRetirementStarted { retirement: r } if *r == retirement));
        assert!(revoked.is_some() && started.is_some());
        assert!(revoked.unwrap() < started.unwrap());

        // A second begin on the same lease is a revoked lease, not a
        // second retirement.
        assert_eq!(
            registry.begin_lease_retirement(lease),
            Err(SlotError::LeaseRevoked)
        );

        // The slot accepts a new lease while the old retirement is
        // still pending — the close/reopen race is safe by construction.
        let lease2 = registry.lease_parent(slot).expect("re-lease");
        assert_ne!(lease, lease2);
        assert!(registry.validate_lease(lease2).is_ok());

        // Completing the old retirement leaves the new lease untouched.
        registry
            .complete_lease_retirement(retirement, LeaseRetirementOutcome::Detached)
            .expect("complete");
        assert!(registry.validate_lease(lease2).is_ok());
        assert_eq!(registry.lease_retirement(lease), None);
        assert_eq!(registry.state(slot), Some(SlotState::Leased));
    }

    #[test]
    fn completion_requires_the_exact_handle() {
        let mut registry = SurfaceSlotRegistry::new();
        let slot = registry.declare_slot(spec()).expect("declare");
        let lease = registry.lease_parent(slot).expect("lease");
        let retirement = registry.begin_lease_retirement(lease).expect("begin");

        // A forged handle — same slot/lease, wrong request id — is
        // stale and completes nothing.
        let forged = LeaseRetirement::new(slot, lease, retirement.request() + 1);
        assert_eq!(
            registry.complete_lease_retirement(forged, LeaseRetirementOutcome::Detached),
            Err(SlotError::StaleRetirement)
        );
        assert_eq!(registry.lease_retirement(lease), Some(retirement));

        // The exact handle completes exactly once, with the typed
        // outcome recorded.
        registry
            .complete_lease_retirement(retirement, LeaseRetirementOutcome::Timeout)
            .expect("complete");
        assert!(
            registry
                .drain_events()
                .contains(&SlotEvent::LeaseRetirementFinished {
                    retirement,
                    outcome: LeaseRetirementOutcome::Timeout,
                })
        );
        assert_eq!(
            registry.complete_lease_retirement(retirement, LeaseRetirementOutcome::Detached),
            Err(SlotError::StaleRetirement),
            "a duplicate ACK is stale"
        );
    }

    #[test]
    fn retirement_survives_slot_recycling_without_aliasing() {
        let mut registry = SurfaceSlotRegistry::new();
        let slot = registry.declare_slot(spec()).expect("declare");
        let lease1 = registry.lease_parent(slot).expect("lease");
        let retirement1 = registry.begin_lease_retirement(lease1).expect("begin");

        // Release the slot mid-retirement and re-declare: the index
        // recycles under a bumped generation.
        registry.release_slot(slot).expect("release");
        assert_eq!(
            registry.lease_retirement(lease1),
            Some(retirement1),
            "slot release must not lose the pending retirement"
        );
        let slot2 = registry.declare_slot(spec()).expect("re-declare");
        assert_eq!(slot2.index(), slot.index());
        assert_ne!(slot2.generation(), slot.generation());
        let lease2 = registry.lease_parent(slot2).expect("lease2");

        // The old generation's retirement still completes — but it
        // names only the old lease; the new generation's lease stays
        // live and valid throughout.
        registry
            .complete_lease_retirement(retirement1, LeaseRetirementOutcome::Detached)
            .expect("complete old");
        assert!(registry.validate_lease(lease2).is_ok());
        assert_eq!(registry.state(slot2), Some(SlotState::Leased));
        assert_eq!(registry.spec(slot2).expect("spec").view, view());
    }

    #[test]
    fn begin_rejects_unknown_revoked_and_forged_leases() {
        let mut registry = SurfaceSlotRegistry::new();
        let slot = registry.declare_slot(spec()).expect("declare");
        let lease = registry.lease_parent(slot).expect("lease");
        registry.release_lease(lease).expect("release");

        assert_eq!(
            registry.begin_lease_retirement(lease),
            Err(SlotError::LeaseRevoked)
        );
        // A never-minted sequence is a revoked-or-invalid token,
        // never a retirement.
        let forged = ruviform_ui::native_slot::SlotLease::encode_parts(slot.index(), 999);
        assert!(registry.begin_lease_retirement(forged).is_err());
    }
}
