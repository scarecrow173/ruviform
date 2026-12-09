//! Non-finite PCM policy vocabulary.
//!
//! These are value types only: classification, scanning, substitution,
//! DSP-state protection, and device-output behavior belong to the processing
//! layers that use this vocabulary.

/// Caller-selected handling for NaN and signed infinities in PCM data.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
/// A policy is selected when a DSP stage, analysis job, or output stream is
/// prepared; changing it is a non-RT reconfiguration.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NonFinitePolicy {
    /// Leave non-finite samples unchanged. Downstream arithmetic follows its
    /// own operation semantics and may change NaN quiet bits or payloads.
    Propagate,
    /// Reject the affected processing unit before stateful processing. The
    /// boundary defines the substitute output needed to satisfy its timing.
    Reject,
    /// Replace every non-finite sample with the finite substitute selected
    /// by the boundary before stateful processing.
    Replace,
}

/// The policy outcome observed for one affected processing unit.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NonFiniteOutcome {
    /// Non-finite samples were passed through unchanged.
    Propagated,
    /// The affected processing unit was rejected before normal processing.
    Rejected,
    /// Non-finite samples were replaced with finite values.
    Replaced,
}

/// Classification of one non-finite PCM sample.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NonFiniteSampleKind {
    /// Any NaN bit pattern. Sign, quiet bit, and payload are intentionally
    /// not part of this vocabulary.
    Nan,
    /// Positive infinity.
    PositiveInfinity,
    /// Negative infinity.
    NegativeInfinity,
}

/// Frame/channel position and classification of one non-finite sample.
///
/// `frame` is relative to the processing block or buffer being reported.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NonFiniteSampleLocation {
    /// Zero-based frame within the reported block.
    pub frame: usize,
    /// Zero-based channel within the reported block.
    pub channel: usize,
    /// Classification of the sample value.
    pub kind: NonFiniteSampleKind,
}

/// Fixed-size report for one block that contained at least one non-finite
/// sample.
///
/// The report carries counts and the first frame-major location only. It is
/// deliberately small and `Copy` so an RT boundary can move it through a
/// preallocated bounded channel without allocation or formatting.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NonFiniteBlockReport {
    /// Zero-based position of the first frame of the block in the stream.
    pub first_frame: u64,
    /// Number of frames in the block.
    pub frames: usize,
    /// Number of channels in the block.
    pub channels: usize,
    /// Number of non-finite samples found in the block.
    pub affected_samples: usize,
    /// Policy outcome applied to this block.
    pub outcome: NonFiniteOutcome,
    /// First affected sample in frame-major scan order.
    pub first_sample: Option<NonFiniteSampleLocation>,
}
