use ruviform_plugin_core::{
    MAX_PARAMETER_LINEAGE_IDS, MAX_PARAMETER_SNAPSHOT_ROWS, ParamFlags, ParamId, ParamInfoOwned,
    ParamWriteRejection, ParameterEnumerationStatus, ParameterGenerationTracker,
    ParameterIdLineage, ParameterInvalidationReason, ParameterPublicationError,
    ParameterScanResult, ParameterSnapshot, ParameterTableValidationError, RESERVED_PARAM_ID,
    validate_parameter_table,
};

fn row(id: u32, name: &str) -> ParamInfoOwned {
    ParamInfoOwned {
        id: ParamId(id),
        name: name.to_owned(),
        unit: String::new(),
        min_value: 0.0,
        max_value: 1.0,
        default_value: 0.0,
        flags: ParamFlags::AUTOMATABLE,
        quantization: None,
    }
}

fn baseline_rows() -> Vec<ParamInfoOwned> {
    vec![row(0, "Gain"), row(1, "Removable")]
}

fn current_snapshot(tracker: &ParameterGenerationTracker) -> &ParameterSnapshot {
    match tracker.status() {
        ParameterEnumerationStatus::Current(snapshot) => snapshot,
        _ => panic!("expected current parameter snapshot"),
    }
}

fn publish_baseline(tracker: &mut ParameterGenerationTracker) {
    tracker.publish(baseline_rows()).unwrap();
}

#[test]
fn unsupported_unknown_and_invalidated_statuses_are_distinct() {
    let unknown = ParameterGenerationTracker::new();
    assert!(matches!(
        unknown.status(),
        ParameterEnumerationStatus::Unknown
    ));
    let unsupported = ParameterGenerationTracker::unsupported();
    assert!(matches!(
        unsupported.status(),
        ParameterEnumerationStatus::Unsupported
    ));

    let mut invalidated = ParameterGenerationTracker::new();
    publish_baseline(&mut invalidated);
    invalidated.invalidate_structural(ParameterInvalidationReason::StructuralChange);
    assert!(matches!(
        invalidated.status(),
        ParameterEnumerationStatus::Invalidated { .. }
    ));
}

#[test]
fn initial_publication_assigns_generation_one() {
    let mut tracker = ParameterGenerationTracker::new();
    assert!(matches!(
        tracker.status(),
        ParameterEnumerationStatus::Unknown
    ));

    let publication = tracker.publish(baseline_rows()).unwrap();

    assert_eq!(publication.generation().get(), 1);
    assert_eq!(publication.enumeration_revision(), 1);
    assert!(publication.generation_advanced());
    let snapshot = current_snapshot(&tracker);
    assert_eq!(snapshot.generation().get(), 1);
    assert_eq!(snapshot.enumeration_revision(), 1);
    assert_eq!(snapshot.params()[0].name, "Gain");
    assert_eq!(snapshot.params()[1].id, ParamId(1));
}

#[test]
fn capability_relevant_fingerprint_change_advances_generation() {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);

    let mut changed = baseline_rows();
    changed[0].max_value = 2.0;
    let publication = tracker.publish(changed).unwrap();

    assert_eq!(publication.generation().get(), 2);
    assert_eq!(publication.enumeration_revision(), 2);
    assert!(publication.generation_advanced());
    assert!(!publication.structural_invalidation_completed());
}

#[test]
fn query_failed_scan_and_partial_scan_do_not_advance_generation() {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);
    let status_after_query = tracker.status().clone();
    assert_eq!(tracker.status(), &status_after_query);

    assert_eq!(
        tracker.apply_scan(ParameterScanResult::Failed).unwrap(),
        None,
    );
    assert_eq!(tracker.status(), &status_after_query);

    let mut partial_valid_rows = baseline_rows();
    partial_valid_rows[0].max_value = 2.0;
    assert_eq!(
        tracker
            .apply_scan(ParameterScanResult::Partial(partial_valid_rows))
            .unwrap(),
        None,
    );
    assert_eq!(tracker.status(), &status_after_query);
    assert_eq!(current_snapshot(&tracker).generation().get(), 1);
    assert_eq!(current_snapshot(&tracker).enumeration_revision(), 1);
}

#[test]
fn display_only_refresh_separates_enumeration_revision_from_generation() {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);

    let mut display_only = baseline_rows();
    display_only[0].name = "Output gain".to_owned();
    display_only[0].unit = "dB".to_owned();
    display_only[0].flags = display_only[0].flags.union(ParamFlags::HIDDEN);
    display_only.reverse();
    let publication = tracker.publish(display_only).unwrap();

    assert!(!publication.generation_advanced());
    assert_eq!(publication.generation().get(), 1);
    assert_eq!(publication.enumeration_revision(), 2);
    let snapshot = current_snapshot(&tracker);
    assert_eq!(snapshot.generation().get(), 1);
    assert_eq!(snapshot.enumeration_revision(), 2);
    assert_eq!(snapshot.params()[0].id, ParamId(1));
}

#[test]
fn invalidation_itself_and_failed_scan_do_not_publish_or_advance_generation() {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);

    tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);

    assert!(tracker.structural_invalidation_pending());
    match tracker.status() {
        ParameterEnumerationStatus::Invalidated {
            last_generation, ..
        } => assert_eq!(last_generation.get(), 1),
        _ => panic!("expected invalidated parameter enumeration status"),
    }

    assert_eq!(
        tracker.apply_scan(ParameterScanResult::Failed).unwrap(),
        None,
    );
    assert!(tracker.structural_invalidation_pending());
    match tracker.status() {
        ParameterEnumerationStatus::Invalidated {
            last_generation, ..
        } => assert_eq!(last_generation.get(), 1),
        _ => panic!("failed scan must preserve invalidated status"),
    }

    assert_eq!(
        tracker
            .apply_scan(ParameterScanResult::Partial(baseline_rows()))
            .unwrap(),
        None,
    );
    assert!(matches!(
        tracker.publish(vec![row(1, "a"), row(1, "duplicate")]),
        Err(ParameterPublicationError::InvalidTable(_))
    ));
    assert!(tracker.structural_invalidation_pending());
    match tracker.status() {
        ParameterEnumerationStatus::Invalidated {
            last_generation, ..
        } => assert_eq!(last_generation.get(), 1),
        _ => panic!("invalid table must preserve invalidated status"),
    }
}

#[test]
fn fingerprint_identical_publication_after_structural_invalidation_advances_generation() {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);
    tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);

    let publication = tracker.publish(baseline_rows()).unwrap();

    assert!(publication.generation_advanced());
    assert!(publication.structural_invalidation_completed());
    assert_eq!(publication.generation().get(), 2);
    assert_eq!(publication.enumeration_revision(), 2);
    assert!(!tracker.structural_invalidation_pending());
    assert_eq!(current_snapshot(&tracker).generation().get(), 2);
}

fn assert_invalid_table_not_published(rows: Vec<ParamInfoOwned>) {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);
    let before_status = tracker.status().clone();
    let before_lineage = tracker.lineage().clone();

    assert!(matches!(
        tracker.publish(rows),
        Err(ParameterPublicationError::InvalidTable(_))
    ));
    assert_eq!(tracker.status(), &before_status);
    assert_eq!(tracker.lineage(), &before_lineage);
    assert_eq!(current_snapshot(&tracker).generation().get(), 1);
    assert_eq!(current_snapshot(&tracker).enumeration_revision(), 1);
}

#[test]
fn invalid_input_is_not_published() {
    assert_invalid_table_not_published(vec![row(1, "a"), row(1, "duplicate")]);
    assert_invalid_table_not_published(vec![row(RESERVED_PARAM_ID.0, "reserved")]);

    let mut reversed = row(2, "reversed");
    reversed.min_value = 2.0;
    reversed.max_value = 1.0;
    assert_invalid_table_not_published(vec![reversed]);

    let mut non_finite_range = row(3, "non-finite range");
    non_finite_range.max_value = f64::INFINITY;
    assert_invalid_table_not_published(vec![non_finite_range]);

    let mut non_finite_default = row(4, "non-finite default");
    non_finite_default.default_value = f64::NAN;
    assert_invalid_table_not_published(vec![non_finite_default]);

    let too_many = (0..=MAX_PARAMETER_SNAPSHOT_ROWS)
        .map(|index| row(u32::try_from(index).unwrap(), "crowded"))
        .collect();
    assert_invalid_table_not_published(too_many);

    assert_eq!(
        validate_parameter_table(&[row(1, "a"), row(1, "duplicate")]),
        Err(ParameterTableValidationError::DuplicateParamId { id: ParamId(1) }),
    );
}

#[test]
fn tombstone_lineage_distinguishes_removed_current_and_never_enumerated_ids() {
    let mut tracker = ParameterGenerationTracker::new();
    publish_baseline(&mut tracker);

    let removal_rows = vec![row(0, "Gain"), row(2, "Removable")];
    tracker.publish(removal_rows).unwrap();

    assert_eq!(
        tracker.lineage().classify(ParamId(1)),
        ParameterIdLineage::Removed,
    );
    assert_eq!(
        tracker.lineage().classify(ParamId(2)),
        ParameterIdLineage::Current,
    );
    assert_eq!(
        tracker.lineage().classify(ParamId(99)),
        ParameterIdLineage::NeverEnumerated,
    );
    assert_eq!(
        tracker.lineage().tombstones().collect::<Vec<_>>(),
        vec![ParamId(1)],
    );

    let readd_rows = vec![row(0, "Gain"), row(1, "Removable"), row(2, "Removable")];
    tracker.publish(readd_rows).unwrap();
    assert_eq!(
        tracker.lineage().classify(ParamId(1)),
        ParameterIdLineage::Current,
    );
    assert_eq!(tracker.lineage().tombstone_count(), 0);
}

#[test]
fn lineage_bound_overflow_rejects_publication_without_dropping_tombstones() {
    let mut tracker = ParameterGenerationTracker::new();
    let first = (0..MAX_PARAMETER_SNAPSHOT_ROWS)
        .map(|index| row(u32::try_from(index).unwrap(), "first"))
        .collect::<Vec<_>>();
    tracker.publish(first).unwrap();

    let second = (MAX_PARAMETER_SNAPSHOT_ROWS..MAX_PARAMETER_LINEAGE_IDS)
        .map(|index| row(u32::try_from(index).unwrap(), "second"))
        .collect::<Vec<_>>();
    tracker.publish(second).unwrap();
    let before_status = tracker.status().clone();
    let before_lineage = tracker.lineage().clone();

    let overflowing = vec![row(
        u32::try_from(MAX_PARAMETER_LINEAGE_IDS).unwrap(),
        "overflow",
    )];
    assert!(matches!(
        tracker.publish(overflowing),
        Err(ParameterPublicationError::LineageLimitExceeded { .. })
    ));
    assert_eq!(tracker.status(), &before_status);
    assert_eq!(tracker.lineage(), &before_lineage);
}

#[test]
fn removal_and_generation_mismatch_rejections_are_independent_tokens() {
    assert_ne!(
        ParamWriteRejection::ParamRemoved,
        ParamWriteRejection::CapabilityGenerationMismatch,
    );
    assert_ne!(
        ParamWriteRejection::ParamRemoved,
        ParamWriteRejection::UnknownParam,
    );
    assert_eq!(
        ParamWriteRejection::ParamRemoved.to_string(),
        "param_removed"
    );
    assert_eq!(
        ParamWriteRejection::CapabilityGenerationMismatch.to_string(),
        "param_capability_generation_mismatch",
    );
}
