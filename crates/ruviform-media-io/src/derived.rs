//! Derived-stream provenance — the non-destructive native/derived
//! boundary vocabulary (Issue #315, RF-CLK-F01).
//!
//! Raw native PCM / format / timestamps stay immutable; every
//! conversion (rate, timebase, sample encoding, normalization) is
//! recorded as a [`DerivedStreamProvenance`] attached to the derived
//! stream — the same "transforms as history, never silent mutation"
//! rule [`NativeAudioFrame`](crate::NativeAudioFrame) applies to PCM,
//! extended to the clock/timestamp axis via [`ClockRelation`].
//!
//! Contract source:
//! `f0fccbd03243:docs/designs/issue-315-multi-device-clock-drift-resampling-design.md`
//! (D4 — Raw Native vs Derived Stream + Provenance layering).

use ruviform_audio_core::device::DeviceId;
use ruviform_audio_core::{AudioFormat, SampleFormat};
use ruviform_media_core::{
    ClockDomainId, ClockEpochId, ClockRelation, Rounding, TimeBase, TimestampProvenance,
};

use crate::error::{Error, ErrorKind, Result};

/// The direction a native device stream carries audio.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum StreamDirection {
    /// Capture direction (device → engine).
    Input,
    /// Playback direction (engine → device).
    Output,
}

/// Identity of one native stream — the anchor a
/// [`DerivedStreamProvenance`] points back to.
///
/// Every field is a *reported* fact: `device` is `None` when the
/// backend exposes no stable id, `epoch` is `None` when the backend
/// exposes no clock-epoch identity — never fabricated.
///
/// **RT contract:** non-RT only — `DeviceId` owns a `String`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StreamRef {
    /// Backend-reported device identity — `None` when unreported.
    pub device: Option<DeviceId>,
    /// Stream direction.
    pub direction: StreamDirection,
    /// The negotiated native format (rate / layout / encoding).
    pub format: AudioFormat,
    /// Clock domain the stream's timestamps belong to.
    pub domain: ClockDomainId,
    /// Clock epoch active when the provenance was minted — `None`
    /// when the backend exposes no epoch identity.
    pub epoch: Option<ClockEpochId>,
}

/// One recorded conversion step on the path from a native stream to a
/// derived stream.
///
/// **RT contract:** non-RT only — owns `String` payloads.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum DerivedTransform {
    /// Explicit rate conversion (resampling). `params_id` is the
    /// deterministic parameter fingerprint of the conversion (e.g. a
    /// `ResampleParams::stable_id`-class identifier) — it must encode
    /// the full parameter set so the step is replayable. Always lossy.
    RateConvert {
        /// Deterministic parameter id of the conversion.
        params_id: String,
    },
    /// Timestamp/timebase remapping with an explicit [`Rounding`]
    /// policy. Affects the timestamp axis only — not sample data —
    /// so it is not classified lossy here; the rounding choice is
    /// recorded for audit.
    TimebaseMap {
        /// Source tick time base.
        from: TimeBase,
        /// Target tick time base.
        to: TimeBase,
        /// Rounding applied once at conversion.
        rounding: Rounding,
    },
    /// Sample-encoding re-encode preserving numeric values
    /// (e.g. `S16` → `F32`, `F32` → `F64`). Does **not** include
    /// amplitude normalization — that is [`Normalize`](Self::Normalize).
    /// Loss classification follows the precision/range rules of
    /// [`DerivedTransform::is_lossy`].
    FormatConvert {
        /// Source sample encoding.
        from: SampleFormat,
        /// Target sample encoding.
        to: SampleFormat,
    },
    /// Amplitude re-scaled into the canonical normalized float range —
    /// same loss class as `PcmTransform::Normalized`: lossy for wide
    /// integer sources and destroys the original scale.
    Normalize,
}

impl DerivedTransform {
    /// Whether this step can discard or alter sample information —
    /// the [`crate::PcmTransform::is_lossy`] classification extended
    /// to the stream axis.
    ///
    /// **RT contract:** non-RT only — `Clone` value access.
    #[must_use]
    pub fn is_lossy(&self) -> bool {
        match self {
            Self::RateConvert { .. } | Self::Normalize => true,
            Self::TimebaseMap { .. } => false,
            Self::FormatConvert { from, to } => format_convert_is_lossy(*from, *to),
        }
    }
}

/// Mantissa bits assumed for a float [`SampleFormat`] when checking
/// integer→float exactness. Unknown future float encodings fall back
/// to the conservative `F32` width — a wider claim is never made
/// without evidence.
fn float_mantissa_bits(format: SampleFormat) -> u32 {
    match format {
        SampleFormat::F64 => 53,
        _ => 24,
    }
}

/// Whether re-encoding `from` → `to` can discard sample information,
/// preserving numeric values (no normalization).
fn format_convert_is_lossy(from: SampleFormat, to: SampleFormat) -> bool {
    if from == to {
        return false;
    }
    if to.is_float() {
        if from.is_float() {
            // F64 → F32 loses mantissa bits; F32 → F64 is exact.
            return to.bits_per_sample() < from.bits_per_sample();
        }
        // int → float: exact iff every `from` value fits the mantissa.
        return u32::from(from.bits_per_sample()) > float_mantissa_bits(to);
    }
    if from.is_float() {
        // float → int always loses (fractional range + quantization).
        return true;
    }
    // int → int.
    let (fb, tb) = (
        u32::from(from.bits_per_sample()),
        u32::from(to.bits_per_sample()),
    );
    if from.is_unsigned() == to.is_unsigned() {
        return tb < fb;
    }
    if from.is_unsigned() {
        // U → S: every unsigned value must fit the signed target —
        // needs one extra bit of headroom.
        tb <= fb
    } else {
        // S → U: negative source values can never be represented.
        true
    }
}

/// The provenance record of one derived stream — which native streams
/// fed it, which conversions were applied, under which clock relation
/// its timestamps were mapped, and how much error that mapping claims.
///
/// `sources` must be non-empty (a derived stream without a native
/// origin is meaningless) — enforced by [`Self::new`]; `transforms`
/// may be empty (a pure re-stamp/copy). `clock_relation` is
/// [`ClockRelation::Incomparable`] when timestamps were carried
/// through unmapped; `error_budget` is meaningful only for
/// `Estimated` relations (0 for `Aligned`).
///
/// **RT contract:** non-RT only — owns `Vec`s.
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedStreamProvenance {
    /// Native streams this derived stream was produced from.
    pub sources: Vec<StreamRef>,
    /// Ordered conversion history applied to reach the derived form.
    pub transforms: Vec<DerivedTransform>,
    /// Clock relation the timestamp mapping used.
    pub clock_relation: ClockRelation,
    /// Worst-case timestamp mapping error claimed, in target ticks —
    /// meaningful only for `Estimated`; `0` for `Aligned`.
    pub error_budget: u64,
    /// Provenance of the whole derived stream — the producer folds
    /// the weakest source/transform/relation provenance here.
    pub provenance: TimestampProvenance,
}

impl DerivedStreamProvenance {
    /// Builds a provenance record — fails with
    /// [`ErrorKind::InvalidValue`] when `sources` is empty.
    ///
    /// **RT contract:** non-RT only — moves the vectors in.
    pub fn new(
        sources: Vec<StreamRef>,
        transforms: Vec<DerivedTransform>,
        clock_relation: ClockRelation,
        error_budget: u64,
        provenance: TimestampProvenance,
    ) -> Result<Self> {
        if sources.is_empty() {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        Ok(Self {
            sources,
            transforms,
            clock_relation,
            error_budget,
            provenance,
        })
    }

    /// Whether any recorded transform can discard sample information.
    ///
    /// **RT contract:** non-RT only — `Vec` access.
    #[must_use]
    pub fn is_lossy(&self) -> bool {
        self.transforms.iter().any(DerivedTransform::is_lossy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_audio_core::{ChannelLayout, SampleRate};
    use ruviform_media_core::ClockDomainId;

    fn stream_ref() -> StreamRef {
        StreamRef {
            device: None,
            direction: StreamDirection::Input,
            format: AudioFormat {
                sample_rate: SampleRate::new(48_000).unwrap(),
                layout: ChannelLayout::Stereo,
                sample_format: SampleFormat::F32,
            },
            domain: ClockDomainId::new(7),
            epoch: None,
        }
    }

    #[test]
    fn format_convert_loss_classification() {
        use SampleFormat as F;
        // Identity and exact widenings are lossless.
        assert!(!format_convert_is_lossy(F::S16, F::F64));
        assert!(!format_convert_is_lossy(F::S16, F::F32)); // 16 ≤ 24 mantissa
        assert!(!format_convert_is_lossy(F::U8, F::F32));
        assert!(!format_convert_is_lossy(F::S24, F::F32)); // 24 ≤ 24
        assert!(!format_convert_is_lossy(F::F32, F::F64));
        assert!(!format_convert_is_lossy(F::S16, F::S24));
        assert!(!format_convert_is_lossy(F::U8, F::S16)); // U→S with headroom
        // Precision/range losses are lossy.
        assert!(format_convert_is_lossy(F::S32, F::F32)); // 32 > 24 mantissa
        assert!(format_convert_is_lossy(F::F64, F::F32));
        assert!(format_convert_is_lossy(F::F32, F::S16)); // float → int
        assert!(format_convert_is_lossy(F::S16, F::U8)); // S → U impossible
        assert!(format_convert_is_lossy(F::U8, F::S8)); // U8 max 255 > S8 max 127
        assert!(format_convert_is_lossy(F::S24, F::S16)); // narrowing
        assert!(format_convert_is_lossy(F::U16, F::U8));
    }

    #[test]
    fn transform_is_lossy_projection() {
        assert!(
            DerivedTransform::RateConvert {
                params_id: "id".to_owned()
            }
            .is_lossy()
        );
        assert!(DerivedTransform::Normalize.is_lossy());
        assert!(
            !DerivedTransform::TimebaseMap {
                from: TimeBase::sample_rate(48_000).unwrap(),
                to: TimeBase::sample_rate(44_100).unwrap(),
                rounding: Rounding::NearestEven,
            }
            .is_lossy()
        );
        assert!(
            DerivedTransform::FormatConvert {
                from: SampleFormat::S32,
                to: SampleFormat::F32,
            }
            .is_lossy()
        );
        assert!(
            !DerivedTransform::FormatConvert {
                from: SampleFormat::S16,
                to: SampleFormat::F32,
            }
            .is_lossy()
        );
    }

    #[test]
    fn provenance_requires_a_source() {
        let rejected = DerivedStreamProvenance::new(
            vec![],
            vec![],
            ClockRelation::Aligned {
                domain: ClockDomainId::new(1),
            },
            0,
            TimestampProvenance::Carried,
        );
        assert_eq!(rejected.unwrap_err().kind(), ErrorKind::InvalidValue);

        let prov = DerivedStreamProvenance::new(
            vec![stream_ref()],
            vec![DerivedTransform::Normalize],
            ClockRelation::Aligned {
                domain: ClockDomainId::new(7),
            },
            0,
            TimestampProvenance::Derived,
        )
        .unwrap();
        assert!(prov.is_lossy());
        assert_eq!(prov.sources.len(), 1);
    }
}
