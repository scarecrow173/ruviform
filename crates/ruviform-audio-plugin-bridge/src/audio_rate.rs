//! Strict admission and offline replay for the V1 Event Chunks wire (#318).

use ruviform_media_core::{MediaTime, PlanGeneration, ScheduleCorrelationToken};
use ruviform_plugin_core::{
    ControlChunkCallBounds, ControlChunkCallScratch, ControlChunkPlan, ControlDeliveryClass,
    ControlRateDomain, ControlResolveStats, Event, EventKind, ParamEvent, ParamId, ParamInfo,
    ParamWriteMeans, ParamWriteRejection, ResolvedControlSegment, materialize_control_chunk_call,
    resolve_control_segments, wire::WIRE_MAX_EVENTS,
};

use crate::{
    CHUNK_MAX_EVENTS_PER_CALL, CHUNK_PLAN_MAX_SEGMENTS, ControlDegradationPolicy,
    ControlDeliveryCapability, ControlDeliveryRejection, ControlDeliveryRequest,
    ControlDeliveryVerdict, ControlResourceBudget, InstallChunkPlanError, RateBudget,
    certify_chunk_delivery, check_param_write_delivery, evaluate_control_delivery,
};

/// Timing is a separate question from wire precision. A measurement is
/// caller-scoped to one artifact, instance configuration, workload and
/// fixed block geometry. This is not a hard real-time guarantee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioRateObservation {
    /// Sample clock of the measured setup.
    pub sample_rate: u32,
    /// Frames in each measured callback.
    pub frames: u32,
    /// Measured pipeline latency including lookahead.
    pub latency_frames: u64,
    /// Measured workload, including held values and reserved other events.
    pub workload: ControlResourceBudget,
    /// Calls with independently verified output, excluding warmup.
    pub verified_calls: u64,
    /// Any lost, failed, substituted, repeated or inaccurate calls outside warmup.
    pub had_failures: bool,
    /// Longest measured callback, including warmup.
    pub peak_callback_ns: u64,
    /// Peak whole-process resident bytes (sum of host and child high-water marks).
    pub peak_resident_bytes: u64,
}

impl AudioRateObservation {
    /// Checks observed delivery and resource limits for the same geometry.
    /// Missing measurements, inaccurate output, overload and deadline misses
    /// never count as capacity. Check the independent allocation/locking
    /// contract separately; timing observations cannot establish it.
    ///
    /// # Errors
    ///
    /// [`AudioRateError::UnverifiedProfile`] if the profile is incomplete,
    /// belongs to a different geometry, or exceeds either limit.
    pub fn check(
        self,
        capability: &ControlDeliveryCapability,
        frames: u32,
        max_resident_bytes: u64,
    ) -> Result<(), AudioRateError> {
        if self.frames != frames
            || frames == 0
            || self.sample_rate == 0
            || capability.frame_base
                != ruviform_media_core::TimeBase::sample_rate(self.sample_rate).ok()
            || capability.latency_frames != Some(self.latency_frames)
            || self.verified_calls == 0
            || self.had_failures
            || self.workload != capability.resource_budget
            || capability.supported_class() != ControlDeliveryClass::AudioRateStream
            || self.peak_resident_bytes == 0
            || self.peak_resident_bytes > max_resident_bytes
            || self.peak_callback_ns == 0
            || u128::from(self.peak_callback_ns) * u128::from(self.sample_rate)
                > u128::from(frames) * 1_000_000_000
        {
            return Err(AudioRateError::UnverifiedProfile);
        }
        Ok(())
    }
}

/// Explicit scope of the requested admission. Neither variant promotes a
/// general backend or an offline-render attestation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AudioRateMode {
    /// Validate value delivery only (including when collecting a new profile).
    WireOnly,
    /// Require independent measurements of the callback and process budget.
    Measured {
        /// Observed calls for this exact configuration.
        observation: AudioRateObservation,
        /// Maximum total resident bytes accepted by this consumer.
        max_resident_bytes: u64,
    },
}

/// Non-RT inputs for one exact, fail-stop admission. The caller owns the
/// evidence: use the row and parameter snapshot of this instance and
/// geometry, not a different artifact or a generic backend.
#[derive(Clone, Copy, Debug)]
pub struct AudioRateAdmission<'a> {
    /// Timing requirement, independent of the wire's value precision.
    pub mode: AudioRateMode,
    /// Measured capability. No inference from grid density or successful install.
    pub capability: &'a ControlDeliveryCapability,
    /// Exactly one record for each target; unrelated IDs are ignored.
    pub params: &'a [ParamInfo],
    /// Also checked at delivery by the existing per-span resolver.
    pub generation: PlanGeneration,
    /// Maximum allowed extra latency; an unreported latency fails closed.
    pub max_latency_frames: u64,
    /// Worst-case wire slots for other sources (authored, live, chase etc.)
    /// in a physical call. Runtime endpoint bounds still apply.
    pub other_events: u32,
    /// Caller-owned identifier echoed at callback activation.
    pub correlation: ScheduleCorrelationToken,
}

/// An exact plan cannot be admitted or replayed. Never downgrade silently.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum AudioRateError {
    /// Missing or inconsistent time base, empty plan or invalid call range.
    InvalidWindow,
    /// Missing, mismatched, inaccurate or over-budget callback profile.
    UnverifiedProfile,
    /// A stale or otherwise undeliverable segment would be skipped.
    Unresolved(ControlResolveStats),
    /// The requested call exceeds bounded scratch or V1 event capacity.
    WireCapacity,
    /// Missing or ambiguous parameter metadata.
    Target(ParamId),
    /// Parameter flags or write precision reject this target.
    Write(ParamId, ParamWriteRejection),
    /// The scoped capability does not meet the actual plan requirements.
    Capability(ControlDeliveryRejection),
    /// The existing queue or attachment checks rejected the plan.
    Install(InstallChunkPlanError),
}

fn bounds(
    plan: &ControlChunkPlan,
    frames: u32,
    other_events: u32,
) -> Result<ControlChunkCallBounds, AudioRateError> {
    if frames == 0 || plan.segments().is_empty() {
        return Err(AudioRateError::InvalidWindow);
    }
    let b = plan.call_scratch_bounds(frames);
    // Check the small fixed bounds before adding, including on 32-bit hosts.
    if b.resolved > CHUNK_PLAN_MAX_SEGMENTS
        || b.chunks > CHUNK_MAX_EVENTS_PER_CALL
        || b.priming + b.chunks > WIRE_MAX_EVENTS.saturating_sub(other_events) as usize
    {
        return Err(AudioRateError::WireCapacity);
    }
    Ok(b)
}

fn resolved_seed(plan: &ControlChunkPlan) -> ResolvedControlSegment {
    let first = plan.segments()[0]; // bounds() rejected empty plans
    ResolvedControlSegment {
        target: first.target,
        start_tick: 0,
        end_tick: 0,
        shape: first.shape,
    }
}

pub(crate) fn admit(
    plan: &ControlChunkPlan,
    frames: u32,
    admission: AudioRateAdmission<'_>,
) -> Result<ControlResourceBudget, AudioRateError> {
    let base = plan.frame_base();
    let cap = admission.capability;
    if cap.frame_base != Some(base) || base.numerator() != 1 {
        return Err(AudioRateError::InvalidWindow);
    }
    if let AudioRateMode::Measured {
        observation,
        max_resident_bytes,
    } = admission.mode
    {
        observation.check(cap, frames, max_resident_bytes)?;
    }
    let b = bounds(plan, frames, admission.other_events)?;
    let mut resolved = [resolved_seed(plan); CHUNK_PLAN_MAX_SEGMENTS];
    let stats =
        resolve_control_segments(plan.segments(), base, admission.generation, &mut resolved);
    if stats.resolved != b.resolved {
        return Err(AudioRateError::Unresolved(stats));
    }
    let class = ControlDeliveryClass::AudioRateStream;
    for segment in plan.segments() {
        let id = segment.target;
        let mut infos = admission.params.iter().filter(|p| p.id == id);
        let (Some(info), None) = (infos.next(), infos.next()) else {
            return Err(AudioRateError::Target(id));
        };
        check_param_write_delivery(cap, info, ParamWriteMeans::AudioRateStream)
            .map_err(|e| AudioRateError::Write(id, e))?;
    }
    if certify_chunk_delivery(cap, plan.grid()).claimable_class != class {
        return Err(AudioRateError::Capability(
            ControlDeliveryRejection::PrecisionUnsupported { required: class },
        ));
    }
    let budget = ControlResourceBudget {
        max_streams_per_block: u32::try_from(b.resolved)
            .map_err(|_| AudioRateError::WireCapacity)?,
        max_values_per_block: u32::try_from(b.priming + b.chunks)
            .map_err(|_| AudioRateError::WireCapacity)?
            + admission.other_events,
    };
    let domain = ControlRateDomain::TransportFrame;
    let request = ControlDeliveryRequest {
        required_class: class,
        required_domain: domain,
        // All laws have already passed resolve_control_segments.
        required_interpolation: resolved[0].shape.interpolation,
        required_rate: Some(RateBudget {
            domain,
            updates_per_second: u64::from(base.denominator()),
        }),
        max_latency_frames: Some(admission.max_latency_frames),
        budget,
        on_degrade: ControlDegradationPolicy::FailStop,
    };
    match evaluate_control_delivery(cap, &request) {
        ControlDeliveryVerdict::Accepted => Ok(budget),
        ControlDeliveryVerdict::Rejected(reason) => Err(AudioRateError::Capability(reason)),
        ControlDeliveryVerdict::Degraded { .. } => Err(AudioRateError::Capability(
            ControlDeliveryRejection::PrecisionUnsupported { required: class },
        )),
    }
}

/// Replays one Playing call **offline**, using the same V1 wire law and
/// priming order as the live node. No scheduling, other event sources or
/// implicit conversion to the higher precision segment-law mode. This is
/// control-value replay, not a plug-in state or offline-render attestation.
///
/// **RT contract:** non-RT only; allocates bounded scratch and an owned result.
///
/// # Errors
///
/// Rejects the whole call on invalid time, scratch/wire overflow, stale
/// generation or an unrepresentable segment. No partial output escapes.
pub fn replay_control_chunks_offline(
    plan: &ControlChunkPlan,
    start: MediaTime,
    frames: u32,
    generation: PlanGeneration,
) -> Result<Vec<Event>, AudioRateError> {
    let b = bounds(plan, frames, 0)?;
    if start.base() != plan.frame_base() || start.value().checked_add(i64::from(frames)).is_none() {
        return Err(AudioRateError::InvalidWindow);
    }
    let seed = resolved_seed(plan);
    let event = Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: seed.target,
            value: seed.shape.start_value,
        }),
    );
    let mut resolved = vec![seed; b.resolved];
    let mut events = vec![event; b.priming + b.chunks];
    let (priming, chunks) = events.split_at_mut(b.priming);
    let result = materialize_control_chunk_call(
        plan,
        start.value(),
        frames,
        generation,
        ControlChunkCallScratch {
            resolved: &mut resolved,
            priming,
            chunks,
        },
    )
    .ok_or(AudioRateError::WireCapacity)?;
    if result.resolve.resolved != b.resolved
        || result.priming.skipped_values != 0
        || result.chunks.skipped_values != 0
    {
        return Err(AudioRateError::Unresolved(result.resolve));
    }
    let held = result.priming.events.len();
    let count = result.chunks.events.len();
    // Every held value is at offset zero. Concatenation in this order
    // preserves equal-offset ties without sorting or allocating again.
    events.copy_within(b.priming..b.priming + count, held);
    events.truncate(held + count);
    Ok(events)
}
