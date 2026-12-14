//! Non-RT preparation and single-epoch admission. Keep native samples
//! untouched; only an admitted prefix may enter a derived stream.
mod fit;
pub use fit::{ClockCalibration, ClockPair, FitMethod, calibrate};
use ruviform_media_core::{
    ClockDomainId, ClockEpochId, ClockGap, ClockIncomparableReason, ClockRateModel, ClockRelation,
    ClockSyncRequest, ClockSyncStatus, DegradationKind, RelationFloor, SyncDegradationPolicy,
    SyncVerdict, TimestampProvenance, evaluate_sync,
};
use ruviform_media_io::{DerivedStreamProvenance, DerivedTransform, StreamRef};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockObservation {
    pub domain: ClockDomainId,
    pub epoch: ClockEpochId,
    pub ticks: Range<u64>,
    pub gap: Option<ClockGap>,
    pub latency_frames: Option<u64>,
    pub buffered_frames: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SyncStop {
    Expired,
    Domain,
    Epoch,
    Gap,
    Range,
    Mapping,
    Relation,
    Buffer,
    UnknownLatency,
    Latency,
}

/// Non-RT decision. Native bypass is not a synchronization claim.
#[derive(Debug)]
#[non_exhaustive]
pub enum Admission<'a, H> {
    Native,
    Aligned { degradations: Vec<DegradationKind> },
    Derived(DerivedBlock<'a, H>),
}

/// The only handle to the admitted history. Dropping the gate or observing
/// a discontinuity discards the old history. Never store it in a native stream.
#[derive(Debug)]
#[non_exhaustive]
pub struct DerivedBlock<'a, H> {
    pub ticks: Range<u64>,
    pub target_start: u64,
    pub degradations: Vec<DegradationKind>,
    pub history: &'a mut H,
    status: &'a ClockSyncStatus,
    domain: ClockDomainId,
}
impl<H> DerivedBlock<'_, H> {
    /// Exact step (input frames / output frame), reciprocal to the
    /// source-to-target model. Does not difference rounded output positions.
    #[must_use]
    pub fn input_step(&self) -> Option<(u128, u128)> {
        let ClockRelation::Estimated {
            model:
                ClockRateModel::Tracked {
                    ratio_num,
                    ratio_den,
                    drift_ppm_num,
                    drift_ppm_den,
                    ..
                },
            ..
        } = self.status.relation
        else {
            return None;
        };
        let den = i128::from(drift_ppm_den) * 1_000_000;
        let factor = u128::try_from(den + i128::from(drift_ppm_num)).ok()?;
        let top = u128::from(ratio_den).checked_mul(u128::try_from(den).ok()?)?;
        let bottom = u128::from(ratio_num).checked_mul(factor)?;
        if top == 0 || bottom == 0 {
            return None;
        }
        let (mut a, mut b) = (top, bottom);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Some((top / a, bottom / a))
    }
    /// Pair this record with the derived samples, not the native input.
    /// `recipe` identifies the processor, initial phase and actual parameters.
    #[must_use]
    pub fn provenance(&self, source: StreamRef, recipe: &str) -> Option<DerivedStreamProvenance> {
        if source.domain != self.domain || source.epoch != self.status.epoch || recipe.is_empty() {
            return None;
        }
        let ClockRelation::Estimated { error_budget, .. } = self.status.relation else {
            return None;
        };
        let (num, den) = self.input_step()?;
        let params_id = format!(
            "clock-v1:{}..{}:target={}:step={num}/{den}:{recipe}",
            self.ticks.start, self.ticks.end, self.target_start
        );
        DerivedStreamProvenance::new(
            vec![source],
            vec![DerivedTransform::RateConvert { params_id }],
            self.status.relation,
            error_budget,
            self.status.provenance,
        )
        .ok()
    }
}

/// One source domain and a single independently measured interval. `H`
/// owns all disposable estimator, interpolation and ratio-cursor state.
/// Construct a fresh gate with fresh history after a stop.
pub struct SyncGate<H> {
    domain: ClockDomainId,
    status: ClockSyncStatus,
    request: ClockSyncRequest,
    history: Option<H>,
    next: Option<u64>,
}
impl<H> SyncGate<H> {
    /// **RT contract:** non-RT only.
    pub fn new(
        domain: ClockDomainId,
        epoch: ClockEpochId,
        relation: ClockRelation,
        request: ClockSyncRequest,
        history: H,
    ) -> Self {
        let provenance = match relation {
            ClockRelation::Aligned { .. } => TimestampProvenance::Carried,
            ClockRelation::Estimated { provenance, .. } => provenance,
            _ => TimestampProvenance::Estimated,
        };
        Self {
            domain,
            request,
            status: ClockSyncStatus {
                relation,
                epoch: Some(epoch),
                gaps: Vec::new(),
                latency_frames: None,
                provenance,
            },
            history: Some(history),
            next: None,
        }
    }
    #[must_use]
    pub fn status(&self) -> &ClockSyncStatus {
        &self.status
    }

    fn stop(&mut self, why: SyncStop) -> SyncStop {
        self.history = None;
        self.status.provenance = TimestampProvenance::Estimated;
        self.status.relation = ClockRelation::incomparable(if why == SyncStop::Epoch {
            ClockIncomparableReason::EpochMismatch
        } else {
            ClockIncomparableReason::MeasurementExpired
        });
        why
    }

    fn monitor(&self, observation: &BlockObservation) -> Result<Vec<DegradationKind>, SyncStop> {
        let mut degradations = match evaluate_sync(&self.status.relation, &self.request) {
            SyncVerdict::Satisfied => Vec::new(),
            SyncVerdict::Degraded { degradations } => degradations,
            _ => return Err(SyncStop::Relation),
        };
        if observation.buffered_frames > self.request.budget.max_buffer_frames {
            return Err(SyncStop::Buffer);
        }
        let latency = observation.latency_frames.ok_or(SyncStop::UnknownLatency)?;
        if latency > self.request.budget.max_latency_frames {
            let kind = DegradationKind::LatencyBoundExceeded;
            let error = match self.status.relation {
                ClockRelation::Estimated { error_budget, .. } => error_budget,
                _ => 0,
            };
            if !matches!(&self.request.on_degrade,SyncDegradationPolicy::DegradeWithExplicitConsent(consent)
                if consent.allows(kind) && error<=consent.max_error_frames)
            {
                return Err(SyncStop::Latency);
            }
            degradations.push(kind);
        }
        Ok(degradations)
    }

    /// Only admits the valid prefix of a block; never rolls the suffix
    /// into the next epoch. Every refusal destroys the old history.
    /// **RT contract:** non-RT only (may release state and allocate).
    pub fn admit(&mut self, observation: &BlockObservation) -> Result<Admission<'_, H>, SyncStop> {
        self.status.latency_frames = observation.latency_frames;
        if self.request.required_relation == RelationFloor::NativeOnly {
            return Ok(Admission::Native);
        }
        if self.history.is_none() {
            return Err(SyncStop::Expired);
        }
        if observation.domain != self.domain || self.domain == ClockDomainId::UNKNOWN {
            return Err(self.stop(SyncStop::Domain));
        }
        if Some(observation.epoch) != self.status.epoch {
            return Err(self.stop(SyncStop::Epoch));
        }
        if let Some(gap) = observation.gap {
            self.status.gaps.push(gap);
            return Err(self.stop(SyncStop::Gap));
        }
        let lo = observation.ticks.start;
        if observation.ticks.is_empty() || self.next.is_some_and(|n| n != lo) {
            return Err(self.stop(SyncStop::Range));
        }
        let mut end = observation.ticks.end;
        let mapped = match self.status.relation {
            ClockRelation::Aligned { domain } if domain == self.domain => None,
            ClockRelation::Estimated {
                model:
                    model @ ClockRateModel::Tracked {
                        valid_until,
                        ratio_den,
                        ratio_num,
                        drift_ppm_num,
                        drift_ppm_den,
                        ..
                    },
                ..
            } => {
                end = end.min(valid_until);
                if lo >= end || !model.valid_at(lo) {
                    return Err(self.stop(SyncStop::Range));
                }
                if ratio_num == 0
                    || ratio_den == 0
                    || drift_ppm_den == 0
                    || i128::from(drift_ppm_den) * 1_000_000 + i128::from(drift_ppm_num) <= 0
                {
                    return Err(self.stop(SyncStop::Mapping));
                }
                let map = |v| model.map_ticks(v).and_then(|t| u64::try_from(t).ok());
                let (Some(first), Some(_)) = (map(lo), map(end - 1)) else {
                    return Err(self.stop(SyncStop::Mapping));
                };
                Some(first)
            }
            _ => return Err(self.stop(SyncStop::Relation)),
        };
        let degradations = self.monitor(observation).map_err(|e| self.stop(e))?;
        self.next = Some(end);
        let Some(target_start) = mapped else {
            return Ok(Admission::Aligned { degradations });
        };
        Ok(Admission::Derived(DerivedBlock {
            ticks: lo..end,
            target_start,
            degradations,
            history: self.history.as_mut().ok_or(SyncStop::Expired)?,
            status: &self.status,
            domain: self.domain,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
    use ruviform_media_core::{ClockEvidence, SyncResourceBudget};
    use ruviform_media_io::StreamDirection;

    #[test]
    fn derived_provenance_is_explicit_and_native_format_unchanged() {
        let domain = ClockDomainId::new(20);
        let epoch = ClockEpochId::new(9);
        let source = StreamRef {
            domain,
            epoch: Some(epoch),
            direction: StreamDirection::Input,
            device: None,
            format: AudioFormat {
                sample_rate: SampleRate::new(44_100).unwrap(),
                layout: ChannelLayout::Stereo,
                sample_format: SampleFormat::F64,
            },
        };
        let relation = ClockRelation::estimated(
            ClockRateModel::tracked(0, 160, 147, 120, 1, 0, 32).unwrap(),
            1,
            ClockEvidence::Measurement {
                observations: 32,
                span_ticks: 31,
            },
        )
        .unwrap();
        let request = ClockSyncRequest {
            required_relation: RelationFloor::EstimatedWithin {
                max_error_frames: 1,
            },
            budget: SyncResourceBudget {
                max_buffer_frames: 64,
                max_error_frames: 1,
                max_latency_frames: 10,
                max_drift_ppm: 120,
            },
            on_degrade: SyncDegradationPolicy::FailStop,
        };
        let mut gate = SyncGate::new(domain, epoch, relation, request, ());
        let Admission::Derived(block) = gate
            .admit(&BlockObservation {
                epoch,
                domain,
                ticks: 0..32,
                gap: None,
                latency_frames: Some(2),
                buffered_frames: 32,
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(block.input_step(), Some((91_875, 100_012)));
        let provenance = block.provenance(source.clone(), "sinc:phase=0").unwrap();
        assert_eq!(provenance.sources, std::slice::from_ref(&source));
        assert_eq!(provenance.clock_relation, relation);
        let DerivedTransform::RateConvert { params_id } = &provenance.transforms[0] else {
            panic!()
        };
        assert_eq!(
            params_id,
            "clock-v1:0..32:target=0:step=91875/100012:sinc:phase=0"
        );
        assert!(
            block
                .provenance(
                    StreamRef {
                        epoch: None,
                        ..source
                    },
                    "sinc"
                )
                .is_none()
        );
    }
}
