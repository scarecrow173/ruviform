//! Standard-neutral parameter *write contract*: which update means a
//! parameter accepts ([`ParamWriteMeans`]), the typed rejection
//! returned when it does not ([`ParamWriteRejection`]), and the
//! validation helpers ([`check_param_write`],
//! [`check_param_write_for`]) plus the opt-in continuous-value
//! coalescing helper ([`coalesce_param_events_latest`]).
//!
//! ## Means versus flags
//!
//! A write means describes *how* an update reaches the plugin; the
//! [`ParamFlags`] on [`ParamInfo`] describe *whether* the parameter
//! accepts it. [`check_param_write`] combines both:
//!
//! - [`ParamWriteMeans::TimedEvent`] — a [`ParamEvent`] delivered
//!   inside an [`EventList`] at a `frame_offset` (the sample-accurate
//!   path). Requires [`ParamFlags::AUTOMATABLE`]; rejected by
//!   [`ParamFlags::READONLY`].
//! - [`ParamWriteMeans::BlockBoundary`] — a block-rate update applied
//!   at frame offset `0`. Does not require `AUTOMATABLE` (no
//!   automation guarantee is implied); still rejected by `READONLY`.
//! - [`ParamWriteMeans::Immediate`] — an out-of-band immediate write.
//!   The neutral contract has no immediate-write verb, so this is
//!   always [`ParamWriteRejection::UnsupportedMeans`].
//! - [`ParamWriteMeans::PerNote`] — per-note/per-voice targeting.
//!   [`EventKind`] carries no note identity, so this is always
//!   [`ParamWriteRejection::UnsupportedMeans`] regardless of
//!   [`ParamFlags::MODULATABLE`] (that flag only reports that the
//!   underlying standard *advertises* per-note modulation).
//! - [`ParamWriteMeans::AudioRateStream`] — audio-rate / sub-frame
//!   continuous control delivery (Issue #318,
//!   [`ControlDeliveryClass::AudioRateStream`]). The flags-level check
//!   is identical to `TimedEvent`; the precision floor is enforced by
//!   consumer/bridge capability composition, which is the producer of
//!   [`ParamWriteRejection::UnsupportedPrecision`].
//!
//! `STEPPED` is deliberately *not* checked here: these helpers take
//! the static [`ParamInfo`] table, which does not carry the
//! quantization rule. The reported rule lives on the post-attach
//! [`ParamInfoOwned`] snapshot row ([`ParamQuantization`], Issue
//! #318) — a consumer holding the snapshot quantizes before writing
//! and must reject continuous requests it cannot quantize.
//!
//! [`ParamEvent`]: crate::ParamEvent
//! [`EventList`]: crate::EventList
//! [`EventKind`]: crate::EventKind
//! [`ParamFlags`]: crate::ParamFlags
//! [`ParamInfo`]: crate::ParamInfo
//! [`ParamInfoOwned`]: crate::ParamInfoOwned
//! [`ParamQuantization`]: crate::ParamQuantization
//! [`ControlDeliveryClass::AudioRateStream`]:
//!     crate::ControlDeliveryClass::AudioRateStream

use ruviform_media_core::MediaTime;

use crate::event::ParamEvent;
use crate::param::{ParamFlags, ParamId, ParamInfo};
use crate::param_snapshot::{
    CapabilityGeneration, ParamInfoOwned, ParameterEnumerationStatus, ParameterIdLineage,
};

/// How a parameter update reaches the plugin.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy — new means (e.g. per-note targeting once [`EventKind`]
/// gains note identity) may be added without breaking downstream
/// `match` arms.
///
/// [`EventKind`]: crate::EventKind
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParamWriteMeans {
    /// A [`ParamEvent`] delivered inside an [`EventList`] at a
    /// `frame_offset` — the sample-accurate path.
    ///
    /// [`ParamEvent`]: crate::ParamEvent
    /// [`EventList`]: crate::EventList
    TimedEvent,
    /// A block-rate update applied at frame offset `0` — the degraded
    /// precision path for targets that do not accept timed events.
    BlockBoundary,
    /// An out-of-band immediate write. The neutral contract has no
    /// immediate-write verb; always rejected as
    /// [`ParamWriteRejection::UnsupportedMeans`].
    Immediate,
    /// Per-note / per-voice targeted update. [`EventKind`] carries no
    /// note identity; always rejected as
    /// [`ParamWriteRejection::UnsupportedMeans`].
    ///
    /// [`EventKind`]: crate::EventKind
    PerNote,
    /// Audio-rate / sub-frame continuous control delivery — the
    /// [`ControlDeliveryClass::AudioRateStream`] path of Issue #318.
    /// The flags-level check is identical to [`Self::TimedEvent`]
    /// (requires [`ParamFlags::AUTOMATABLE`], rejects `READONLY`);
    /// the precision floor — whether the backend can actually deliver
    /// at this class — is enforced by consumer/bridge capability
    /// composition: callers shipping this means must go through the
    /// bridge's `check_param_write_delivery`, which produces
    /// [`ParamWriteRejection::UnsupportedPrecision`] on backends
    /// whose [`crate::ControlDeliveryClass::AudioRateStream`] row is
    /// not `Verified`. Passing this means to [`check_param_write`]
    /// or [`check_param_write_for`] alone checks flags only — the
    /// known boundary this split accepts.
    ///
    /// The means names the *request*; the class actually delivered is
    /// a property of the chosen wire — e.g. a per-sample
    /// [`crate::ControlChunkGrid`] reaches `AudioRateStream` while a
    /// coarser grid is honestly `FrameAccurateEvent` (see
    /// [`crate::ControlChunkGrid::delivered_class`]).
    ///
    /// [`ControlDeliveryClass::AudioRateStream`]:
    ///     crate::ControlDeliveryClass::AudioRateStream
    /// [`ParamFlags::AUTOMATABLE`]: crate::ParamFlags::AUTOMATABLE
    AudioRateStream,
}

/// Why a parameter write was rejected — a defined rejection, never a
/// silent misapplication.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParamWriteRejection {
    /// [`ParamFlags::READONLY`] is set — the host may not write this
    /// parameter at all.
    ReadOnly,
    /// [`ParamFlags::AUTOMATABLE`] is clear — the parameter does not
    /// accept timed (automation) updates.
    NotAutomatable,
    /// The requested [`ParamWriteMeans`] is not part of the neutral
    /// contract (e.g. immediate writes, per-note targeting).
    UnsupportedMeans,
    /// The requested precision (e.g. sample-accurate) cannot be
    /// honored for this target — the caller must degrade or refuse.
    /// Produced by capability composition — the bridge's
    /// `check_param_write_delivery` returns it for
    /// [`ParamWriteMeans::AudioRateStream`] on backends without a
    /// `Verified` audio-rate row; [`check_param_write`] itself does
    /// not produce it.
    UnsupportedPrecision,
    /// No [`ParamInfo`] with the requested [`ParamId`] exists — the
    /// binding targets a parameter the plugin does not enumerate.
    UnknownParam,
    /// この instance の過去の capability generationでは enumerate されたが、
    /// 現在 snapshotには存在しない [`ParamId`] への write。instance が一度も
    /// enumerateしていない id を示す [`ParamWriteRejection::UnknownParam`] とは
    /// 区別する。
    ParamRemoved,
    /// write token が stale capability generationを保持している。id が現在
    /// snapshotに残っていても、旧 tokenを自動的に再 bindしない。
    CapabilityGenerationMismatch,
    /// The supplied value was `NaN`/`±inf`. Normally unreachable
    /// because [`ParamValue::new`](crate::ParamValue::new) is the
    /// single authority rejecting non-finite input; retained for
    /// callers translating external, unvalidated representations.
    NonFiniteValue,
}

impl core::fmt::Display for ParamWriteRejection {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = match self {
            Self::ReadOnly => "param_readonly",
            Self::NotAutomatable => "param_not_automatable",
            Self::UnsupportedMeans => "param_unsupported_means",
            Self::UnsupportedPrecision => "param_unsupported_precision",
            Self::UnknownParam => "param_unknown",
            Self::ParamRemoved => "param_removed",
            Self::CapabilityGenerationMismatch => "param_capability_generation_mismatch",
            Self::NonFiniteValue => "param_non_finite",
        };
        f.write_str(text)
    }
}

/// Checks whether `info` accepts a write via `means`.
///
/// Read-only is checked after the means itself is known to be
/// supported, so `Immediate`/`PerNote` report `UnsupportedMeans`
/// rather than `ReadOnly` even on a read-only parameter — the means
/// is the more fundamental rejection.
///
/// **RT contract:** RT-suitable — pure flag test, allocation-free.
///
/// # Errors
///
/// [`ParamWriteRejection`] per the module-level means × flags matrix.
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::{
///     ParamFlags, ParamId, ParamInfo, ParamWriteMeans, check_param_write,
/// };
///
/// const GAIN: ParamInfo = ParamInfo {
///     id: ParamId(0),
///     name: "Gain",
///     unit: "dB",
///     min_value: -60.0,
///     max_value: 12.0,
///     default_value: 0.0,
///     flags: ParamFlags::AUTOMATABLE,
/// };
/// assert!(check_param_write(&GAIN, ParamWriteMeans::TimedEvent).is_ok());
/// assert!(check_param_write(&GAIN, ParamWriteMeans::PerNote).is_err());
/// ```
pub fn check_param_write(
    info: &ParamInfo,
    means: ParamWriteMeans,
) -> Result<(), ParamWriteRejection> {
    check_param_write_flags(info.flags, means)
}

fn check_param_write_flags(
    flags: ParamFlags,
    means: ParamWriteMeans,
) -> Result<(), ParamWriteRejection> {
    match means {
        ParamWriteMeans::BlockBoundary => {
            if flags.contains(ParamFlags::READONLY) {
                Err(ParamWriteRejection::ReadOnly)
            } else {
                Ok(())
            }
        }
        ParamWriteMeans::TimedEvent | ParamWriteMeans::AudioRateStream => {
            if flags.contains(ParamFlags::READONLY) {
                Err(ParamWriteRejection::ReadOnly)
            } else if !flags.contains(ParamFlags::AUTOMATABLE) {
                Err(ParamWriteRejection::NotAutomatable)
            } else {
                Ok(())
            }
        }
        ParamWriteMeans::Immediate | ParamWriteMeans::PerNote => {
            Err(ParamWriteRejection::UnsupportedMeans)
        }
    }
}

fn check_param_write_owned(
    info: &ParamInfoOwned,
    means: ParamWriteMeans,
) -> Result<(), ParamWriteRejection> {
    check_param_write_flags(info.flags, means)
}

/// capability generationに pin された writeを、host観測の snapshot/statusと
/// parent-side lineageへ照合する単一の authoritative validation helper。
///
/// 判定順序は rf#1090 design §5 に従う。
///
/// 1. `lineage` が [`ParameterIdLineage::NeverEnumerated`] なら
///    [`ParamWriteRejection::UnknownParam`]。removal判定や flags判定より先に返す。
/// 2. statusが [`ParameterEnumerationStatus::Current`] で、token generationと
///    現在 generationが一致し、idが現在 rowsにあるなら flags/means検証へ進む。
/// 3. `Invalidated`、`Unsupported`、`Unknown` では write capabilityが確立していない
///    ため fail-closed の [`ParamWriteRejection::CapabilityGenerationMismatch`]。
/// 4. generation不一致で idが現在 rowsにないなら [`ParamWriteRejection::ParamRemoved`]。
/// 5. generation不一致で idが現在 rowsにあるなら
///    [`ParamWriteRejection::CapabilityGenerationMismatch`]。
///
/// `lineage` は callerが観測した instance-local な分類であり、host authoritative
/// tombstoneそのものではない。routing（別 target/別 instance/binding generation）の
/// 判定はこの関数の外で先に行うこと。`Unsupported` と `Unknown` を成功へ潰さない
/// 一方、現行の中立 write語彙には両者の専用 variantがないため、ここでは誤配送防止を
/// 優先して `CapabilityGenerationMismatch` に保守的に分類する。
///
/// **RT contract:** non-RT only — snapshot rowsを走査する。RT callbackからは呼ばない。
///
/// # Errors
///
/// stale identity、removed/unknown id、unsupported means、read-only/non-automatable
/// flagsに対応する [`ParamWriteRejection`] を返す。
pub fn check_param_write_capability(
    status: &ParameterEnumerationStatus,
    lineage: ParameterIdLineage,
    id: ParamId,
    token_generation: CapabilityGeneration,
    means: ParamWriteMeans,
) -> Result<(), ParamWriteRejection> {
    if matches!(lineage, ParameterIdLineage::NeverEnumerated) {
        return Err(ParamWriteRejection::UnknownParam);
    }
    let ParameterEnumerationStatus::Current(snapshot) = status else {
        return Err(ParamWriteRejection::CapabilityGenerationMismatch);
    };
    match snapshot.params().iter().find(|info| info.id == id) {
        Some(info) if token_generation == snapshot.generation() => {
            check_param_write_owned(info, means)
        }
        Some(_) => Err(ParamWriteRejection::CapabilityGenerationMismatch),
        None => Err(ParamWriteRejection::ParamRemoved),
    }
}

/// Checks whether the parameter `id` in `params` accepts a write via
/// `means` — [`ParamWriteRejection::UnknownParam`] when `params` does
/// not enumerate `id`.
///
/// **RT contract:** RT-suitable — bounded `O(n)` scan, allocation-free.
///
/// # Errors
///
/// [`ParamWriteRejection::UnknownParam`] when `id` is absent; otherwise
/// the [`check_param_write`] result for the matching [`ParamInfo`].
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::{
///     ParamFlags, ParamId, ParamInfo, ParamWriteMeans, check_param_write_for,
/// };
///
/// const PARAMS: [ParamInfo; 1] = [ParamInfo {
///     id: ParamId(0),
///     name: "Gain",
///     unit: "",
///     min_value: 0.0,
///     max_value: 1.0,
///     default_value: 0.0,
///     flags: ParamFlags::AUTOMATABLE,
/// }];
/// assert!(check_param_write_for(&PARAMS, ParamId(0), ParamWriteMeans::TimedEvent).is_ok());
/// assert!(check_param_write_for(&PARAMS, ParamId(9), ParamWriteMeans::TimedEvent).is_err());
/// ```
pub fn check_param_write_for(
    params: &[ParamInfo],
    id: ParamId,
    means: ParamWriteMeans,
) -> Result<(), ParamWriteRejection> {
    match params.iter().find(|info| info.id == id) {
        Some(info) => check_param_write(info, means),
        None => Err(ParamWriteRejection::UnknownParam),
    }
}

/// A parameter event with its absolute media position — the shape a
/// consumer assembles before lowering into a `TransportPlan`.
///
/// **RT contract:** non-RT build-side type — plan construction is a
/// non-RT operation by design.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TimedParamEvent {
    /// Absolute media position the event is due at.
    pub position: MediaTime,
    /// The parameter change payload.
    pub event: ParamEvent,
}

/// Opt-in capacity coalescing: keeps only the latest value of each
/// *contiguous* run of [`ParamEvent`]s that share both `position` and
/// `param_id`.
///
/// Deliberately conservative — events are only merged when the run is
/// contiguous (a different `param_id` between two events for the same
/// target blocks merging) and every merged event is a `ParamValue`
/// change, so no irreversible event and no other parameter is ever
/// folded in. The default path does *not* coalesce: capacity overflow
/// is a defined fault; this helper exists for consumers that
/// explicitly opt into latest-wins compression of continuous
/// automation.
///
/// The input is stable-sorted by `position` in place first, so
/// same-position groups keep their original relative order and the
/// surviving representative is the last one the caller appended.
///
/// **RT contract:** non-RT — allocates scratch internally; call on
/// the plan-build side only.
///
/// # Examples
///
/// ```
/// use ruviform_media_core::{MediaTime, TimeBase};
/// use ruviform_plugin_core::{
///     ParamEvent, ParamId, ParamValue, TimedParamEvent, coalesce_param_events_latest,
/// };
///
/// let pos = MediaTime::new(64, TimeBase::COMMON_90K);
/// let mut events = vec![
///     TimedParamEvent { position: pos, event: ParamEvent { param_id: ParamId(1), value: ParamValue::new(0.3).unwrap() } },
///     TimedParamEvent { position: pos, event: ParamEvent { param_id: ParamId(1), value: ParamValue::new(0.8).unwrap() } },
/// ];
/// coalesce_param_events_latest(&mut events);
/// assert_eq!(events.len(), 1);
/// assert_eq!(events[0].event.value.get(), 0.8);
/// ```
pub fn coalesce_param_events_latest(events: &mut Vec<TimedParamEvent>) {
    events.sort_by_key(|entry| entry.position);
    let mut write = 0usize;
    for read in 0..events.len() {
        let current = events[read];
        let is_last_of_run = events.get(read + 1).is_none_or(|next| {
            next.position != current.position || next.event.param_id != current.event.param_id
        });
        if is_last_of_run {
            events[write] = current;
            write += 1;
        }
    }
    events.truncate(write);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::param::ParamValue;

    const fn param(id: u32, flags: ParamFlags) -> ParamInfo {
        ParamInfo {
            id: ParamId(id),
            name: "p",
            unit: "",
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.0,
            flags,
        }
    }

    #[test]
    fn timed_event_requires_automatable_and_writable() {
        let ok = param(0, ParamFlags::AUTOMATABLE);
        assert_eq!(check_param_write(&ok, ParamWriteMeans::TimedEvent), Ok(()));

        let plain = param(1, ParamFlags::NONE);
        assert_eq!(
            check_param_write(&plain, ParamWriteMeans::TimedEvent),
            Err(ParamWriteRejection::NotAutomatable),
        );

        let readonly = param(2, ParamFlags::AUTOMATABLE.union(ParamFlags::READONLY));
        assert_eq!(
            check_param_write(&readonly, ParamWriteMeans::TimedEvent),
            Err(ParamWriteRejection::ReadOnly),
        );
    }

    #[test]
    fn block_boundary_allows_non_automatable_but_not_readonly() {
        let plain = param(1, ParamFlags::NONE);
        assert_eq!(
            check_param_write(&plain, ParamWriteMeans::BlockBoundary),
            Ok(()),
        );
        let readonly = param(2, ParamFlags::READONLY);
        assert_eq!(
            check_param_write(&readonly, ParamWriteMeans::BlockBoundary),
            Err(ParamWriteRejection::ReadOnly),
        );
    }

    #[test]
    fn immediate_and_per_note_are_unsupported_means() {
        let ok = param(0, ParamFlags::AUTOMATABLE.union(ParamFlags::MODULATABLE));
        for means in [ParamWriteMeans::Immediate, ParamWriteMeans::PerNote] {
            assert_eq!(
                check_param_write(&ok, means),
                Err(ParamWriteRejection::UnsupportedMeans),
            );
        }
    }

    #[test]
    fn check_for_unknown_param_rejected() {
        let params = [param(0, ParamFlags::AUTOMATABLE)];
        assert_eq!(
            check_param_write_for(&params, ParamId(7), ParamWriteMeans::TimedEvent),
            Err(ParamWriteRejection::UnknownParam),
        );
        assert_eq!(
            check_param_write_for(&params, ParamId(0), ParamWriteMeans::TimedEvent),
            Ok(()),
        );
    }

    #[test]
    fn removal_and_generation_mismatch_are_distinct_display_tokens() {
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
        assert_eq!(
            ParamWriteRejection::UnknownParam.to_string(),
            "param_unknown"
        );
    }

    #[test]
    fn capability_write_validation_orders_identity_before_flags() {
        use crate::param_snapshot::{
            ParamInfoOwned, ParameterGenerationTracker, ParameterIdLineage,
            ParameterInvalidationReason,
        };

        fn row(id: u32, flags: ParamFlags) -> ParamInfoOwned {
            ParamInfoOwned {
                id: ParamId(id),
                name: "p".to_owned(),
                unit: String::new(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
                flags,
                quantization: None,
            }
        }

        let mut tracker = ParameterGenerationTracker::new();
        tracker
            .publish(vec![row(1, ParamFlags::AUTOMATABLE)])
            .unwrap();
        let generation = match tracker.status() {
            ParameterEnumerationStatus::Current(snapshot) => snapshot.generation(),
            _ => panic!("initial publication must be current"),
        };

        assert_eq!(
            check_param_write_capability(
                tracker.status(),
                ParameterIdLineage::NeverEnumerated,
                ParamId(99),
                generation,
                ParamWriteMeans::TimedEvent,
            ),
            Err(ParamWriteRejection::UnknownParam),
        );
        assert_eq!(
            check_param_write_capability(
                tracker.status(),
                ParameterIdLineage::Current,
                ParamId(1),
                generation,
                ParamWriteMeans::TimedEvent,
            ),
            Ok(()),
        );

        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
        assert_eq!(
            check_param_write_capability(
                tracker.status(),
                ParameterIdLineage::Removed,
                ParamId(1),
                generation,
                ParamWriteMeans::TimedEvent,
            ),
            Err(ParamWriteRejection::CapabilityGenerationMismatch),
            "invalidated generation must not be resolved as removed before re-enumeration"
        );

        tracker
            .publish(vec![row(
                1,
                ParamFlags::AUTOMATABLE.union(ParamFlags::READONLY),
            )])
            .unwrap();
        assert_eq!(
            check_param_write_capability(
                tracker.status(),
                ParameterIdLineage::Current,
                ParamId(1),
                generation,
                ParamWriteMeans::TimedEvent,
            ),
            Err(ParamWriteRejection::CapabilityGenerationMismatch),
            "stale identity wins over the current row's READONLY flag"
        );
    }

    #[test]
    fn capability_write_validation_distinguishes_removed_id() {
        use crate::param_snapshot::{
            ParamInfoOwned, ParameterGenerationTracker, ParameterIdLineage,
            ParameterInvalidationReason,
        };

        fn row(id: u32) -> ParamInfoOwned {
            ParamInfoOwned {
                id: ParamId(id),
                name: "p".to_owned(),
                unit: String::new(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
                flags: ParamFlags::AUTOMATABLE,
                quantization: None,
            }
        }

        let mut tracker = ParameterGenerationTracker::new();
        tracker.publish(vec![row(1)]).unwrap();
        let old_generation = match tracker.status() {
            ParameterEnumerationStatus::Current(snapshot) => snapshot.generation(),
            _ => panic!("initial publication must be current"),
        };
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
        tracker.publish(vec![row(2)]).unwrap();

        assert_eq!(
            check_param_write_capability(
                tracker.status(),
                ParameterIdLineage::Removed,
                ParamId(1),
                old_generation,
                ParamWriteMeans::TimedEvent,
            ),
            Err(ParamWriteRejection::ParamRemoved),
        );
    }

    #[test]
    fn coalesce_keeps_latest_of_contiguous_run() {
        use ruviform_media_core::TimeBase;
        let pos = |t| MediaTime::new(t, TimeBase::COMMON_90K);
        let ev = |id, v| TimedParamEvent {
            position: pos(64),
            event: ParamEvent {
                param_id: ParamId(id),
                value: ParamValue::new(v).unwrap(),
            },
        };
        let mut events = vec![
            TimedParamEvent {
                position: pos(96),
                ..ev(1, 0.1)
            },
            ev(1, 0.3),
            ev(2, 0.9),
            ev(1, 0.8),
        ];
        coalesce_param_events_latest(&mut events);
        // Sorted by position: [1@64=.3, 2@64=.9, 1@64=.8, 1@96=.1]
        // The two id=1 events at pos 64 are NOT contiguous (id=2 in
        // between) so both survive; only contiguous runs collapse.
        assert_eq!(events.len(), 4);
        assert_eq!(events[0].event.value.get(), 0.3);
        assert_eq!(events[2].event.value.get(), 0.8);
        assert_eq!(events[3].position, pos(96));
    }

    #[test]
    fn coalesce_collapses_contiguous_same_param_run() {
        use ruviform_media_core::TimeBase;
        let pos = MediaTime::new(64, TimeBase::COMMON_90K);
        let ev = |id, v| TimedParamEvent {
            position: pos,
            event: ParamEvent {
                param_id: ParamId(id),
                value: ParamValue::new(v).unwrap(),
            },
        };
        let mut events = vec![ev(1, 0.1), ev(1, 0.5), ev(1, 0.9), ev(2, 0.4)];
        coalesce_param_events_latest(&mut events);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event.param_id, ParamId(1));
        assert_eq!(events[0].event.value.get(), 0.9);
        assert_eq!(events[1].event.param_id, ParamId(2));
    }
}
