//! Reusable terminal device-output boundary for non-finite PCM.
//!
//! The boundary is mechanism only: scan/apply the configured
//! [`NonFinitePolicy`], advance the device-timeline output cursor for every
//! presented block, update atomic cumulative counters, and hand fixed-size
//! reports to the non-RT side through a bounded ring. Product meanings such
//! as transport state, xrun policy, or device recovery stay with consumers.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ruviform_audio_core::{
    AudioBufferViewMut, NonFiniteBlockReport, NonFiniteOutcome, NonFinitePolicy,
};
use ruviform_rt::{Consumer, Producer, RtContext, channel};

use crate::typed::{GraphProcessor, NodeIo, ProcessorIoGeometry};

/// Default capacity of the bounded RT → non-RT non-finite event ring.
pub const DEFAULT_NONFINITE_NOTIFICATION_CAPACITY: usize = 64;

/// Preparation-time terminal non-finite output policy configuration.
///
/// The policy and replacement value are fixed before callbacks start.
/// Changing them is a non-RT reconfiguration: prepare a replacement
/// boundary/processor through the consumer's ordinary non-RT graph or
/// stream configuration path. The event ring never grows after
/// construction.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TerminalNonFiniteConfig {
    /// Policy applied to non-finite samples observed at the terminal
    /// device-output boundary.
    pub policy: NonFinitePolicy,
    /// Finite substitute used by [`NonFinitePolicy::Replace`]. Positive zero
    /// is the default and conventional RT substitute.
    pub replacement: f32,
    /// Fixed capacity of the RT → non-RT event ring.
    pub notification_capacity: usize,
}

impl Default for TerminalNonFiniteConfig {
    fn default() -> Self {
        Self {
            policy: NonFinitePolicy::Propagate,
            replacement: 0.0,
            notification_capacity: DEFAULT_NONFINITE_NOTIFICATION_CAPACITY,
        }
    }
}

impl TerminalNonFiniteConfig {
    fn validate(self) -> Result<(), TerminalNonFiniteError> {
        if !self.replacement.is_finite() {
            return Err(TerminalNonFiniteError::InvalidReplacement);
        }
        if self.notification_capacity == 0 {
            return Err(TerminalNonFiniteError::InvalidNotificationCapacity);
        }
        Ok(())
    }
}

/// Terminal boundary preparation failure.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** non-RT only — configuration error vocabulary.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TerminalNonFiniteError {
    /// The configured replacement value was NaN or infinite.
    InvalidReplacement,
    /// The notification ring capacity was zero.
    InvalidNotificationCapacity,
    /// The processor geometry cannot prepare a bounded scratch block.
    InvalidGeometry,
}

impl core::fmt::Display for TerminalNonFiniteError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidReplacement => f.write_str("non-finite replacement must be finite"),
            Self::InvalidNotificationCapacity => {
                f.write_str("non-finite notification capacity must be non-zero")
            }
            Self::InvalidGeometry => f.write_str("invalid non-finite output geometry"),
        }
    }
}

impl std::error::Error for TerminalNonFiniteError {}

/// Point-in-time terminal non-finite output counters.
///
/// Counts are cumulative for the lifetime of the boundary. Event records
/// can be dropped when their bounded ring is full;
/// `dropped_notifications` makes that loss observable.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalNonFiniteStats {
    /// Number of output blocks containing at least one non-finite sample.
    pub affected_blocks: u64,
    /// Total number of non-finite samples observed before policy application.
    pub affected_samples: u64,
    /// Number of fixed-size event records dropped because the ring was full.
    pub dropped_notifications: u64,
}

/// Point-in-time terminal geometry accounting counters.
///
/// `output_frames` on the boundary is the device-timeline cursor and
/// advances for every callback, including a bounded geometry fault. This
/// separate accounting makes the fallback distinguishable: valid frames
/// count only blocks that matched the prepared geometry and passed through
/// the non-finite mechanics, while fault counters count callbacks whose
/// output was positive-zero silence because the RT geometry was invalid.
/// Compile-time validation should reject such embeddings before activation;
/// these counters are the bounded last-resort observation path, not a
/// substitute for compile-time rejection.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalNonFiniteGeometryStats {
    /// Frames that matched the prepared geometry and were processed by the
    /// terminal non-finite mechanics.
    pub valid_output_frames: u64,
    /// Number of blocks written as positive-zero silence because geometry
    /// validation failed at runtime.
    pub fault_blocks: u64,
    /// Total device-timeline frames covered by geometry-fault blocks.
    pub fault_frames: u64,
    /// Fault blocks whose input port was missing or had the wrong channel count.
    pub input_mismatch_blocks: u64,
    /// Fault blocks whose output port was missing or had the wrong channel count.
    pub output_mismatch_blocks: u64,
    /// Fault blocks whose callback frame count exceeded prepared scratch.
    pub frames_bound_mismatch_blocks: u64,
}

#[derive(Debug, Default)]
struct SharedTerminalNonFiniteTelemetry {
    affected_blocks: AtomicU64,
    affected_samples: AtomicU64,
    dropped_notifications: AtomicU64,
    valid_output_frames: AtomicU64,
    fault_blocks: AtomicU64,
    fault_frames: AtomicU64,
    input_mismatch_blocks: AtomicU64,
    output_mismatch_blocks: AtomicU64,
    frames_bound_mismatch_blocks: AtomicU64,
}

impl SharedTerminalNonFiniteTelemetry {
    fn snapshot(&self) -> TerminalNonFiniteStats {
        TerminalNonFiniteStats {
            affected_blocks: self.affected_blocks.load(Ordering::Relaxed),
            affected_samples: self.affected_samples.load(Ordering::Relaxed),
            dropped_notifications: self.dropped_notifications.load(Ordering::Relaxed),
        }
    }

    fn geometry_snapshot(&self) -> TerminalNonFiniteGeometryStats {
        TerminalNonFiniteGeometryStats {
            valid_output_frames: self.valid_output_frames.load(Ordering::Relaxed),
            fault_blocks: self.fault_blocks.load(Ordering::Relaxed),
            fault_frames: self.fault_frames.load(Ordering::Relaxed),
            input_mismatch_blocks: self.input_mismatch_blocks.load(Ordering::Relaxed),
            output_mismatch_blocks: self.output_mismatch_blocks.load(Ordering::Relaxed),
            frames_bound_mismatch_blocks: self.frames_bound_mismatch_blocks.load(Ordering::Relaxed),
        }
    }

    fn record_valid_frames(&self, frames: usize) {
        self.valid_output_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
    }

    fn record_geometry_fault(
        &self,
        frames: usize,
        input_mismatch: bool,
        output_mismatch: bool,
        frames_bound_mismatch: bool,
    ) {
        self.fault_blocks.fetch_add(1, Ordering::Relaxed);
        self.fault_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
        if input_mismatch {
            self.input_mismatch_blocks.fetch_add(1, Ordering::Relaxed);
        }
        if output_mismatch {
            self.output_mismatch_blocks.fetch_add(1, Ordering::Relaxed);
        }
        if frames_bound_mismatch {
            self.frames_bound_mismatch_blocks
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Non-RT owner and observation handle for a terminal non-finite output
/// boundary.
///
/// Prepare this handle together with either [`TerminalNonFiniteOutput`]
/// for an owner that already has a contiguous mutable terminal buffer, or
/// [`TerminalNonFiniteProcessor`] for insertion into a typed consumer
/// graph. The handle owns one generation's ring consumer and shares
/// atomics with the RT half; it never mutates the fixed policy. Handles
/// prepared through branch methods share stream-scoped counters and output
/// position while keeping notification rings generation-local.
///
/// **RT contract:** all methods are non-RT only.
pub struct TerminalNonFiniteBoundary {
    notifications: Mutex<Consumer<NonFiniteBlockReport>>,
    telemetry: Arc<SharedTerminalNonFiniteTelemetry>,
    output_frames: Arc<AtomicU64>,
}

impl TerminalNonFiniteBoundary {
    fn prepare_output_with_state(
        config: TerminalNonFiniteConfig,
        telemetry: Arc<SharedTerminalNonFiniteTelemetry>,
        output_frames: Arc<AtomicU64>,
    ) -> Result<(Self, TerminalNonFiniteOutput), TerminalNonFiniteError> {
        config.validate()?;
        let (producer, consumer) = channel(config.notification_capacity);
        let boundary = Self {
            notifications: Mutex::new(consumer),
            telemetry,
            output_frames,
        };
        let output = TerminalNonFiniteOutput {
            policy: config.policy,
            replacement: config.replacement,
            producer,
            telemetry: Arc::clone(&boundary.telemetry),
            output_frames: Arc::clone(&boundary.output_frames),
        };
        Ok((boundary, output))
    }

    /// Prepares a boundary whose RT half scans and applies policy directly
    /// to a contiguous terminal output buffer.
    ///
    /// # Errors
    ///
    /// [`TerminalNonFiniteError::InvalidReplacement`] when the replacement
    /// is not finite, or [`TerminalNonFiniteError::InvalidNotificationCapacity`]
    /// when the event capacity is zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use ruviform_audio::{TerminalNonFiniteBoundary, TerminalNonFiniteConfig};
    /// use ruviform_audio_core::{AudioBufferViewMut, NonFinitePolicy};
    /// use ruviform_rt::RtContext;
    ///
    /// let config = TerminalNonFiniteConfig {
    ///     policy: NonFinitePolicy::Replace,
    ///     replacement: 0.0,
    ///     notification_capacity: 4,
    /// };
    /// let (boundary, mut output) = TerminalNonFiniteBoundary::prepare_output(config).unwrap();
    /// // 2 frames × 2 channels, channel-major planar.
    /// let mut pcm = [0.5, f32::INFINITY, 0.25, f32::NAN];
    /// let mut view = AudioBufferViewMut::try_new(&mut pcm, 2, 2).unwrap();
    /// output.process_output(&mut view, &RtContext::mint());
    ///
    /// assert!(view.data().iter().all(|sample| sample.is_finite()));
    /// let events = boundary.drain_events();
    /// assert_eq!(events.len(), 1);
    /// assert_eq!(events[0].affected_samples, 2);
    /// assert_eq!(boundary.output_frames(), 2);
    /// ```
    pub fn prepare_output(
        config: TerminalNonFiniteConfig,
    ) -> Result<(Self, TerminalNonFiniteOutput), TerminalNonFiniteError> {
        Self::prepare_output_with_state(
            config,
            Arc::new(SharedTerminalNonFiniteTelemetry::default()),
            Arc::new(AtomicU64::new(0)),
        )
    }

    /// Prepares another output generation for the same terminal stream.
    ///
    /// The returned boundary owns an independent bounded event ring, while
    /// cumulative counters and the output-frame cursor are shared with this
    /// boundary. Successive non-RT reconfigurations therefore keep output
    /// positions continuous instead of restarting at frame zero. When events
    /// from multiple generations are drained together, merge them by
    /// [`NonFiniteBlockReport::first_frame`]. Use [`prepare_output`](Self::prepare_output)
    /// rather than a branch for an independent terminal stream.
    ///
    /// # Errors
    ///
    /// Returns the same configuration errors as
    /// [`prepare_output`](Self::prepare_output).
    pub fn prepare_output_branch(
        &self,
        config: TerminalNonFiniteConfig,
    ) -> Result<(Self, TerminalNonFiniteOutput), TerminalNonFiniteError> {
        Self::prepare_output_with_state(
            config,
            Arc::clone(&self.telemetry),
            Arc::clone(&self.output_frames),
        )
    }

    /// Prepares a typed-graph processor with input scratch allocated
    /// for blocks of at most `max_frames` frames.
    ///
    /// `channels` and `max_frames` bound every RT processing pass. They are
    /// preparation geometry, not mutable callback state. The processor
    /// exposes this exact geometry to the typed compiler; a typed node with
    /// a different input or output channel count, or a compiler frame bound
    /// above `max_frames`, is rejected before activation.
    ///
    /// # Errors
    ///
    /// Returns the same configuration errors as
    /// [`prepare_output`](Self::prepare_output), or
    /// [`TerminalNonFiniteError::InvalidGeometry`] when `channels` or
    /// `max_frames` is zero or the bounded `f32` scratch size overflows.
    pub fn prepare_processor(
        config: TerminalNonFiniteConfig,
        channels: usize,
        max_frames: usize,
    ) -> Result<(Self, TerminalNonFiniteProcessor), TerminalNonFiniteError> {
        let (boundary, output) = Self::prepare_output(config)?;
        let processor = TerminalNonFiniteProcessor::with_output(output, channels, max_frames)?;
        Ok((boundary, processor))
    }

    /// Prepares another typed-graph processor generation for the same
    /// terminal stream.
    ///
    /// This is the consumer-graph reconfiguration form of
    /// [`prepare_output_branch`](Self::prepare_output_branch): scratch and
    /// the event ring are generation-local, while cumulative counters and
    /// the output-frame cursor remain continuous across plan republish.
    ///
    /// # Errors
    ///
    /// Returns the same configuration and geometry errors as
    /// [`prepare_processor`](Self::prepare_processor).
    pub fn prepare_processor_branch(
        &self,
        config: TerminalNonFiniteConfig,
        channels: usize,
        max_frames: usize,
    ) -> Result<(Self, TerminalNonFiniteProcessor), TerminalNonFiniteError> {
        let (boundary, output) = self.prepare_output_branch(config)?;
        let processor = TerminalNonFiniteProcessor::with_output(output, channels, max_frames)?;
        Ok((boundary, processor))
    }

    /// Drains pending fixed-size non-finite event reports in oldest-first
    /// order from this generation's ring.
    ///
    /// A full ring drops newer reports on the RT side; observe that loss
    /// through [`TerminalNonFiniteStats::dropped_notifications`]. Branch
    /// generations have independent rings, so a consumer draining more than
    /// one generation merges their reports by
    /// [`NonFiniteBlockReport::first_frame`].
    ///
    /// **RT contract:** non-RT only — allocates the returned vector and
    /// takes the non-RT consumer mutex.
    #[allow(clippy::must_use_candidate)]
    pub fn drain_events(&self) -> Vec<NonFiniteBlockReport> {
        let mut consumer = self
            .notifications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut reports = Vec::new();
        while let Ok(report) = consumer.try_pop() {
            reports.push(report);
        }
        reports
    }

    /// Reads the cumulative non-finite output counters.
    ///
    /// **RT contract:** non-RT only — monitoring accessor.
    #[must_use]
    pub fn stats(&self) -> TerminalNonFiniteStats {
        self.telemetry.snapshot()
    }

    /// Reads cumulative geometry accounting counters.
    ///
    /// These counters distinguish frames accepted by the terminal mechanics
    /// from positive-zero fallback frames caused by runtime geometry faults.
    ///
    /// **RT contract:** non-RT only — monitoring accessor.
    #[must_use]
    pub fn geometry_stats(&self) -> TerminalNonFiniteGeometryStats {
        self.telemetry.geometry_snapshot()
    }

    /// Reads the cumulative number of terminal output frames reserved on
    /// the device timeline, including finite blocks, policy-rejected blocks,
    /// and bounded geometry-fault fallback blocks.
    ///
    /// This is a stream position cursor, not a count of valid processed
    /// frames. Use [`geometry_stats`](Self::geometry_stats) for the valid
    /// versus faulted frame accounting. Reported block positions remain
    /// exact because the RT side reserves each block's range before
    /// scanning it.
    ///
    /// **RT contract:** non-RT only — monitoring accessor.
    #[must_use]
    pub fn output_frames(&self) -> u64 {
        self.output_frames.load(Ordering::Relaxed)
    }
}

/// RT half of a terminal non-finite boundary for owners that already hold
/// a contiguous mutable output buffer.
///
/// `Session` composes this type directly. Consumer graph owners normally
/// use [`TerminalNonFiniteProcessor`], which adapts the same mechanics to
/// typed graph input/output slots with prepare-time scratch.
///
/// **RT contract:** [`process_output`](Self::process_output) is
/// RT-suitable — bounded by `frames × channels`, allocation-free,
/// non-blocking, and performs no I/O or formatting.
pub struct TerminalNonFiniteOutput {
    policy: NonFinitePolicy,
    replacement: f32,
    producer: Producer<NonFiniteBlockReport>,
    telemetry: Arc<SharedTerminalNonFiniteTelemetry>,
    output_frames: Arc<AtomicU64>,
}

impl TerminalNonFiniteOutput {
    fn begin_block(&self, frames: usize) -> u64 {
        self.output_frames
            .fetch_add(frames as u64, Ordering::Relaxed)
    }

    fn process_planar(&mut self, data: &mut [f32], channels: usize, frames: usize) {
        let first_frame = self.begin_block(frames);
        self.telemetry.record_valid_frames(frames);
        let Ok(scan) = ruviform_dsp::scan_planar_f32(data, channels) else {
            return;
        };
        if scan.non_finite_samples == 0 {
            return;
        }

        let outcome = match self.policy {
            NonFinitePolicy::Propagate => NonFiniteOutcome::Propagated,
            NonFinitePolicy::Replace => {
                for sample in data.iter_mut() {
                    if !sample.is_finite() {
                        *sample = self.replacement;
                    }
                }
                NonFiniteOutcome::Replaced
            }
            // `Reject` is the intentional silence case. Future variants cannot
            // be constructed by this build, but the non-exhaustive enum requires
            // a total match; silence is the conservative device-output fallback
            // and avoids panicking in RT.
            _ => {
                data.fill(0.0);
                NonFiniteOutcome::Rejected
            }
        };

        self.telemetry
            .affected_blocks
            .fetch_add(1, Ordering::Relaxed);
        self.telemetry
            .affected_samples
            .fetch_add(scan.non_finite_samples as u64, Ordering::Relaxed);
        let report = NonFiniteBlockReport {
            first_frame,
            frames,
            channels,
            affected_samples: scan.non_finite_samples,
            outcome,
            first_sample: scan.first_sample,
        };
        if self.producer.try_push(report).is_err() {
            self.telemetry
                .dropped_notifications
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Applies the terminal output policy to one contiguous planar output
    /// block.
    ///
    /// The block's frame count is always reserved in the output-frame
    /// cursor before scanning. `Propagate` leaves samples unchanged,
    /// `Replace` substitutes every non-finite sample with the configured
    /// finite replacement, and `Reject` writes positive-zero silence for
    /// the whole affected block. All three count as valid terminal output
    /// frames and advance the shared device-timeline cursor.
    pub fn process_output(&mut self, out: &mut AudioBufferViewMut<'_, f32>, _ctx: &RtContext) {
        let channels = out.channels();
        let frames = out.frames();
        self.process_planar(out.data_mut(), channels, frames);
    }
}

/// Typed-graph terminal non-finite processor.
///
/// The processor owns input scratch allocated at prepare time. Each
/// RT pass copies the input port into that scratch, applies the shared
/// terminal boundary mechanics exactly once, then writes the bounded
/// result to the output port. Insert it as the final processor between a
/// consumer graph's master output chain and its device sink.
///
/// **RT contract:** [`GraphProcessor::process`] is RT-suitable — bounded
/// by `frames × channels`, allocation-free, non-blocking, and performs no
/// I/O or formatting.
pub struct TerminalNonFiniteProcessor {
    output: TerminalNonFiniteOutput,
    channels: usize,
    max_frames: usize,
    scratch: Vec<f32>,
}

impl TerminalNonFiniteProcessor {
    fn with_output(
        output: TerminalNonFiniteOutput,
        channels: usize,
        max_frames: usize,
    ) -> Result<Self, TerminalNonFiniteError> {
        if channels == 0 || max_frames == 0 {
            return Err(TerminalNonFiniteError::InvalidGeometry);
        }
        let len = channels
            .checked_mul(max_frames)
            .ok_or(TerminalNonFiniteError::InvalidGeometry)?;
        let bytes = len
            .checked_mul(size_of::<f32>())
            .ok_or(TerminalNonFiniteError::InvalidGeometry)?;
        if bytes > isize::MAX as usize {
            return Err(TerminalNonFiniteError::InvalidGeometry);
        }
        Ok(Self {
            output,
            channels,
            max_frames,
            scratch: vec![0.0; len],
        })
    }

    fn write_scratch_output(&self, io: &mut NodeIo<'_>, frames: usize) {
        if let Some(mut output) = io.output(0) {
            for channel in 0..self.channels {
                if let Some(dst) = output.channel_mut(channel) {
                    let start = channel * frames;
                    dst[..frames].copy_from_slice(&self.scratch[start..start + frames]);
                }
            }
        }
    }

    fn write_zero_output(io: &mut NodeIo<'_>, frames: usize) {
        if let Some(mut output) = io.output(0) {
            for channel in 0..output.channels() {
                if let Some(dst) = output.channel_mut(channel) {
                    dst[..frames].fill(0.0);
                }
            }
        }
    }
}

impl GraphProcessor for TerminalNonFiniteProcessor {
    fn io_geometry(&self) -> ProcessorIoGeometry {
        ProcessorIoGeometry::PlanarF32SingleInputSingleOutput {
            input_channels: self.channels,
            output_channels: self.channels,
            max_frames: self.max_frames,
        }
    }

    fn process(&mut self, io: &mut NodeIo<'_>, _ctx: &RtContext) {
        let frames = io.frames();
        if frames == 0 {
            return;
        }

        let input = io.input(0);
        let input_matches = io.inputs() == 1
            && input
                .as_ref()
                .is_some_and(|input| input.channels() == self.channels);
        let output_matches = io.outputs() == 1
            && io
                .output(0)
                .is_some_and(|output| output.channels() == self.channels);
        let frames_bound_mismatch = frames > self.max_frames;
        if !input_matches || !output_matches || frames_bound_mismatch {
            self.output.begin_block(frames);
            self.output.telemetry.record_geometry_fault(
                frames,
                !input_matches,
                !output_matches,
                frames_bound_mismatch,
            );
            Self::write_zero_output(io, frames);
            return;
        }

        let len = frames * self.channels;
        if let Some(input) = input {
            for channel in 0..self.channels {
                let start = channel * frames;
                if let Some(src) = input.channel(channel) {
                    self.scratch[start..start + frames].copy_from_slice(&src[..frames]);
                } else {
                    self.scratch[start..start + frames].fill(0.0);
                }
            }
        }

        self.output
            .process_planar(&mut self.scratch[..len], self.channels, frames);
        self.write_scratch_output(io, frames);
    }
}

#[cfg(test)]
mod tests {
    use ruviform_audio_core::{NonFiniteOutcome, NonFiniteSampleKind};

    use super::*;

    fn config(policy: NonFinitePolicy, capacity: usize) -> TerminalNonFiniteConfig {
        TerminalNonFiniteConfig {
            policy,
            replacement: 0.0,
            notification_capacity: capacity,
        }
    }

    fn process(
        output: &mut TerminalNonFiniteOutput,
        pcm: &mut [f32],
        channels: usize,
        frames: usize,
    ) {
        let mut view = AudioBufferViewMut::try_new(pcm, channels, frames).unwrap();
        output.process_output(&mut view, &RtContext::mint());
    }

    #[test]
    fn terminal_output_replace_scans_applies_and_accounts_output_frames() {
        let (boundary, mut output) =
            TerminalNonFiniteBoundary::prepare_output(config(NonFinitePolicy::Replace, 4)).unwrap();

        let mut finite = [0.25f32; 6];
        process(&mut output, &mut finite, 2, 3);
        assert_eq!(boundary.output_frames(), 3);
        assert_eq!(boundary.drain_events().len(), 0);
        assert_eq!(boundary.stats().affected_blocks, 0);

        // Channel-major planar stereo, four frames: +Inf at ch0/frame2,
        // NaN at ch1/frame1.
        let mut pcm = [0.5, 0.5, f32::INFINITY, 0.5, 0.5, f32::NAN, 0.5, 0.5];
        process(&mut output, &mut pcm, 2, 4);

        assert!(pcm.iter().all(|sample| sample.is_finite()));
        assert_eq!(pcm[2].to_bits(), 0.0f32.to_bits());
        assert_eq!(pcm[5].to_bits(), 0.0f32.to_bits());
        assert_eq!(pcm[0], 0.5);
        assert_eq!(pcm[4], 0.5);
        assert_eq!(boundary.output_frames(), 7);

        let events = boundary.drain_events();
        assert_eq!(events.len(), 1);
        let event = events[0];
        assert_eq!(event.first_frame, 3);
        assert_eq!(event.frames, 4);
        assert_eq!(event.channels, 2);
        assert_eq!(event.affected_samples, 2);
        assert_eq!(event.outcome, NonFiniteOutcome::Replaced);
        let first = event.first_sample.unwrap();
        assert_eq!((first.frame, first.channel), (1, 1));
        assert_eq!(first.kind, NonFiniteSampleKind::Nan);

        let stats = boundary.stats();
        assert_eq!(stats.affected_blocks, 1);
        assert_eq!(stats.affected_samples, 2);
        assert_eq!(stats.dropped_notifications, 0);
        let geometry = boundary.geometry_stats();
        assert_eq!(geometry.valid_output_frames, 7);
        assert_eq!(geometry.fault_blocks, 0);
    }

    #[test]
    fn terminal_output_reject_positive_zero_preserves_frame_count_and_position() {
        let (boundary, mut output) =
            TerminalNonFiniteBoundary::prepare_output(config(NonFinitePolicy::Reject, 4)).unwrap();

        let mut finite = [0.25f32; 4];
        process(&mut output, &mut finite, 2, 2);
        assert_eq!(finite, [0.25; 4]);

        let mut pcm = [0.5, f32::INFINITY, 0.5, 0.5, f32::NAN, 0.5];
        process(&mut output, &mut pcm, 2, 3);

        assert_eq!(pcm, [0.0; 6]);
        assert!(
            pcm.iter()
                .all(|sample| sample.to_bits() == 0.0f32.to_bits())
        );
        assert_eq!(boundary.output_frames(), 5);

        let events = boundary.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].first_frame, 2);
        assert_eq!(events[0].frames, 3);
        assert_eq!(events[0].channels, 2);
        assert_eq!(events[0].outcome, NonFiniteOutcome::Rejected);
    }

    #[test]
    fn terminal_output_branch_shares_counters_and_output_position() {
        let (first_boundary, mut first_output) =
            TerminalNonFiniteBoundary::prepare_output(config(NonFinitePolicy::Replace, 2)).unwrap();
        let mut first_pcm = [0.5, f32::INFINITY, 0.5, 0.5];
        process(&mut first_output, &mut first_pcm, 2, 2);
        assert_eq!(first_boundary.output_frames(), 2);

        let (second_boundary, mut second_output) = first_boundary
            .prepare_output_branch(config(NonFinitePolicy::Reject, 2))
            .unwrap();
        let mut second_pcm = [0.5, f32::NAN, 0.5, 0.5];
        process(&mut second_output, &mut second_pcm, 2, 2);

        assert_eq!(second_pcm, [0.0; 4]);
        assert_eq!(first_boundary.output_frames(), 4);
        assert_eq!(second_boundary.output_frames(), 4);
        let first_events = first_boundary.drain_events();
        let second_events = second_boundary.drain_events();
        assert_eq!(first_events.len(), 1);
        assert_eq!(second_events.len(), 1);
        assert_eq!(first_events[0].first_frame, 0);
        assert_eq!(second_events[0].first_frame, 2);
        assert_eq!(second_events[0].outcome, NonFiniteOutcome::Rejected);

        let first_stats = first_boundary.stats();
        let second_stats = second_boundary.stats();
        assert_eq!(first_stats, second_stats);
        assert_eq!(first_stats.affected_blocks, 2);
        assert_eq!(first_stats.affected_samples, 2);
    }

    #[test]
    fn terminal_output_ring_full_drops_newest_reports_and_counts_loss() {
        let (boundary, mut output) =
            TerminalNonFiniteBoundary::prepare_output(config(NonFinitePolicy::Replace, 1)).unwrap();

        for _ in 0..3 {
            let mut pcm = [0.5, f32::INFINITY, 0.5, f32::NAN];
            process(&mut output, &mut pcm, 2, 2);
        }

        let events = boundary.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].first_frame, 0);
        let stats = boundary.stats();
        assert_eq!(stats.affected_blocks, 3);
        assert_eq!(stats.affected_samples, 6);
        assert_eq!(stats.dropped_notifications, 2);
        assert_eq!(boundary.output_frames(), 6);
    }

    #[test]
    fn terminal_prepare_validation_rejects_invalid_configuration_and_geometry() {
        let mut cfg = config(NonFinitePolicy::Replace, 1);
        cfg.replacement = f32::NAN;
        assert!(matches!(
            TerminalNonFiniteBoundary::prepare_output(cfg),
            Err(TerminalNonFiniteError::InvalidReplacement)
        ));

        cfg.replacement = 0.0;
        cfg.notification_capacity = 0;
        assert!(matches!(
            TerminalNonFiniteBoundary::prepare_output(cfg),
            Err(TerminalNonFiniteError::InvalidNotificationCapacity)
        ));

        cfg.notification_capacity = 1;
        assert!(matches!(
            TerminalNonFiniteBoundary::prepare_processor(cfg, 0, 64),
            Err(TerminalNonFiniteError::InvalidGeometry)
        ));
        assert!(matches!(
            TerminalNonFiniteBoundary::prepare_processor(cfg, 2, 0),
            Err(TerminalNonFiniteError::InvalidGeometry)
        ));
    }

    /// RT contract: scan/apply, counters, output-frame accounting, and the
    /// bounded event push allocate nothing after warm-up.
    #[test]
    fn rt_terminal_nonfinite_output_no_alloc() {
        let (boundary, mut output) =
            TerminalNonFiniteBoundary::prepare_output(config(NonFinitePolicy::Replace, 4)).unwrap();
        let mut warm = [0.5, f32::INFINITY, 0.5, f32::NAN];
        process(&mut output, &mut warm, 2, 2);
        let _ = boundary.drain_events();

        let mut pcm = [0.5, f32::INFINITY, 0.5, f32::NAN];
        assert_no_alloc::assert_no_alloc(|| {
            process(&mut output, &mut pcm, 2, 2);
        });
        assert!(pcm.iter().all(|sample| sample.is_finite()));
        assert_eq!(boundary.stats().affected_blocks, 2);
    }
}
