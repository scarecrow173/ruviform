//! Device session: owns the `OutputStream` and wires the RT data
//! callback to the active [`GraphPlan`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ruviform_audio_core::device::{
    Device, DeviceError, OutputErrorCallback, OutputStream, OutputStreamConfig,
};
use ruviform_audio_core::{NonFiniteBlockReport, NonFiniteOutcome, NonFinitePolicy};
use ruviform_rt::{Consumer, Producer, RtContext, channel};

use crate::plan::PlanSwap;

/// Default capacity of the bounded RT → non-RT non-finite event ring.
pub const DEFAULT_NONFINITE_NOTIFICATION_CAPACITY: usize = 64;

/// Stream preparation-time non-finite output policy.
///
/// The policy and replacement value are fixed before callbacks start. Changing
/// them is a non-RT reconfiguration: open a new session or replace the graph
/// through the ordinary non-RT configuration path. The event ring never grows
/// after construction.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SessionNonFiniteConfig {
    /// Policy applied to non-finite samples observed at the device-output
    /// boundary.
    pub policy: NonFinitePolicy,
    /// Finite substitute used by [`NonFinitePolicy::Replace`]. Positive zero
    /// is the default and conventional RT substitute.
    pub replacement: f32,
    /// Fixed capacity of the RT → non-RT event ring.
    pub notification_capacity: usize,
}

impl Default for SessionNonFiniteConfig {
    fn default() -> Self {
        Self {
            policy: NonFinitePolicy::Propagate,
            replacement: 0.0,
            notification_capacity: DEFAULT_NONFINITE_NOTIFICATION_CAPACITY,
        }
    }
}

/// Point-in-time non-finite output counters.
///
/// Counts are cumulative for the lifetime of the session. Event records can
/// be dropped when their bounded ring is full; `dropped_notifications` makes
/// that loss observable.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionNonFiniteStats {
    /// Number of output blocks containing at least one non-finite sample.
    pub affected_blocks: u64,
    /// Total number of non-finite samples observed before policy application.
    pub affected_samples: u64,
    /// Number of fixed-size event records dropped because the ring was full.
    pub dropped_notifications: u64,
}

#[derive(Debug, Default)]
struct SharedNonFiniteTelemetry {
    affected_blocks: AtomicU64,
    affected_samples: AtomicU64,
    dropped_notifications: AtomicU64,
}

struct RtNonFiniteOutput {
    policy: NonFinitePolicy,
    replacement: f32,
    producer: Producer<NonFiniteBlockReport>,
    telemetry: Arc<SharedNonFiniteTelemetry>,
    next_frame: u64,
}

impl RtNonFiniteOutput {
    /// Applies the terminal output policy after graph processing.
    ///
    /// This scan is bounded by frames × channels. It performs no allocation,
    /// lock wait, I/O, or string formatting. A full event ring drops the new
    /// record and increments the drop counter.
    fn apply(&mut self, out: &mut ruviform_audio_core::AudioBufferViewMut<'_, f32>) {
        let first_frame = self.next_frame;
        let frames = out.frames();
        self.next_frame = self.next_frame.wrapping_add(frames as u64);

        let Ok(scan) = ruviform_dsp::scan_planar_f32(out.data(), out.channels()) else {
            return;
        };
        if scan.non_finite_samples == 0 {
            return;
        }

        let outcome = match self.policy {
            NonFinitePolicy::Propagate => NonFiniteOutcome::Propagated,
            NonFinitePolicy::Replace => {
                for sample in out.data_mut() {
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
                out.data_mut().fill(0.0);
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
            channels: out.channels(),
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
}

/// Session construction/operation failure.
///
/// **RT contract:** non-RT only.
#[non_exhaustive]
#[derive(Debug)]
pub enum SessionError {
    /// The device rejected the stream open.
    Open(DeviceError),
    /// `start`/`stop` was refused.
    Stream(DeviceError),
    /// The configured replacement value was NaN or infinite.
    InvalidNonFiniteReplacement,
    /// The notification ring capacity was zero.
    InvalidNotificationCapacity,
}

impl core::fmt::Display for SessionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Open(e) => write!(f, "open output stream failed: {e:?}"),
            Self::Stream(e) => write!(f, "stream control failed: {e:?}"),
            Self::InvalidNonFiniteReplacement => {
                f.write_str("non-finite replacement must be finite")
            }
            Self::InvalidNotificationCapacity => {
                f.write_str("non-finite notification capacity must be non-zero")
            }
        }
    }
}

impl std::error::Error for SessionError {}

/// A live output session. Owns the stream; the callback keeps running
/// until the session is dropped.
///
/// **Field order is load-bearing** (declaration order = drop order):
/// `stream` — which owns the data callback, which owns the `RtPlan`
/// and its `Retirer` — drops before `swap`, which owns the
/// `DropCollector`. Retirements pushed by `RtPlan::drop` therefore
/// always land in a live collector, and plans still queued when the
/// collector drops run their destructors on this (non-RT) teardown
/// thread — never on the RT callback.
///
/// The non-finite policy is the terminal device-output seam. It guarantees
/// the values, frame count, and position accounting leaving the session. DSP
/// history protection for `Reject` belongs before the stateful DSP call and is
/// composed through `ruviform-dsp`'s `NonFiniteStageBoundary`; this terminal
/// seam cannot rewind a graph node that has already run.
///
/// **RT contract:** construction/`start`/`stop`/drop are non-RT only.
pub struct Session {
    stream: Box<dyn OutputStream>,
    swap: PlanSwap,
    notifications: Mutex<Consumer<NonFiniteBlockReport>>,
    telemetry: Arc<SharedNonFiniteTelemetry>,
}

impl Session {
    /// Opens an output stream with the default non-finite configuration:
    /// propagate, positive-zero replacement, and the default bounded event
    /// capacity.
    ///
    /// # Errors
    ///
    /// [`SessionError::Open`] when the device refuses the stream.
    pub fn open(
        device: &dyn Device,
        config: OutputStreamConfig,
        plan: crate::plan::GraphPlan,
    ) -> Result<Self, SessionError> {
        Self::open_with_non_finite_policy(device, config, plan, SessionNonFiniteConfig::default())
    }

    /// Opens an output stream with a caller-selected non-finite output
    /// policy fixed before callbacks start.
    ///
    /// `Propagate` leaves observed samples unchanged. `Replace` replaces
    /// every non-finite output sample with `replacement`. `Reject` replaces
    /// the entire affected output block with predetermined positive-zero
    /// silence. All three preserve the callback frame count and advance the
    /// session's output position. Affected blocks update atomic counters and
    /// enqueue one fixed-size report while capacity remains.
    ///
    /// # Errors
    ///
    /// [`SessionError::Open`] when the device refuses the stream,
    /// [`SessionError::InvalidNonFiniteReplacement`] when the replacement is
    /// not finite, or [`SessionError::InvalidNotificationCapacity`] when the
    /// event capacity is zero.
    pub fn open_with_non_finite_policy(
        device: &dyn Device,
        config: OutputStreamConfig,
        plan: crate::plan::GraphPlan,
        non_finite: SessionNonFiniteConfig,
    ) -> Result<Self, SessionError> {
        if !non_finite.replacement.is_finite() {
            return Err(SessionError::InvalidNonFiniteReplacement);
        }
        if non_finite.notification_capacity == 0 {
            return Err(SessionError::InvalidNotificationCapacity);
        }

        let (swap, rt_plan) = PlanSwap::new(plan);
        let mut rt_plan = Some(rt_plan);
        let (producer, consumer) = channel(non_finite.notification_capacity);
        let telemetry = Arc::new(SharedNonFiniteTelemetry::default());
        let mut rt_non_finite = Some(RtNonFiniteOutput {
            policy: non_finite.policy,
            replacement: non_finite.replacement,
            producer,
            telemetry: Arc::clone(&telemetry),
            next_frame: 0,
        });
        let callback = Box::new(
            move |mut out: ruviform_audio_core::AudioBufferViewMut<'_, f32>,
                  _info: ruviform_audio_core::device::OutputCallbackInfo| {
                let Some(rt_plan) = rt_plan.as_mut() else {
                    return;
                };
                let Some(plan) = rt_plan.active() else { return };
                let ctx = RtContext::mint();
                plan.drive(&mut out, &ctx);
                if let Some(non_finite) = rt_non_finite.as_mut() {
                    non_finite.apply(&mut out);
                }
            },
        );
        let error_cb: OutputErrorCallback = Box::new(|_e: DeviceError| {});
        let stream = device
            .open_output_stream(&config, callback, error_cb)
            .map_err(SessionError::Open)?;
        Ok(Self {
            stream,
            swap,
            notifications: Mutex::new(consumer),
            telemetry,
        })
    }

    /// Publishes a replacement plan; the RT side picks it up on the next
    /// callback block.
    ///
    /// **RT contract:** non-RT only.
    pub fn swap(&self, plan: crate::plan::GraphPlan) {
        self.swap.swap(plan);
    }

    /// Drops every plan retired by the RT side so far, running the
    /// destructors on the calling thread — the explicit drain point
    /// for sessions that never call [`swap`](Self::swap).
    ///
    /// Returns the number of dropped plans.
    ///
    /// **RT contract:** non-RT only — runs destructors, bounded by the
    /// queued count.
    // must_use_candidate: the drain itself is the contract — the count
    // is advisory, so callers may legitimately ignore it.
    #[allow(clippy::must_use_candidate)]
    pub fn drain_retired(&self) -> usize {
        self.swap.drain_retired()
    }

    /// Cumulative count of retired plans leaked because the retire
    /// channel was full (leak-on-full — never dropped on the RT
    /// side). Zero is the healthy steady state; non-zero means the
    /// retire capacity or drain cadence is undersized.
    ///
    /// **RT contract:** non-RT only — monitoring accessor.
    #[must_use]
    pub fn retired_overflows(&self) -> usize {
        self.swap.retired_overflows()
    }

    /// Drains pending fixed-size non-finite event reports.
    ///
    /// Reports are oldest-first. A full ring drops newer reports on the RT
    /// side; observe that loss through
    /// [`SessionNonFiniteStats::dropped_notifications`].
    ///
    /// **RT contract:** non-RT only — allocates the returned vector and takes
    /// the non-RT consumer mutex.
    #[allow(clippy::must_use_candidate)]
    pub fn drain_non_finite_events(&self) -> Vec<NonFiniteBlockReport> {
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
    pub fn non_finite_stats(&self) -> SessionNonFiniteStats {
        SessionNonFiniteStats {
            affected_blocks: self.telemetry.affected_blocks.load(Ordering::Relaxed),
            affected_samples: self.telemetry.affected_samples.load(Ordering::Relaxed),
            dropped_notifications: self.telemetry.dropped_notifications.load(Ordering::Relaxed),
        }
    }

    /// Starts output delivery.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SessionError::Stream`] when the backend refuses.
    pub fn start(&self) -> Result<(), SessionError> {
        self.stream.start().map_err(SessionError::Stream)
    }

    /// Stops output delivery.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SessionError::Stream`] when the backend refuses.
    pub fn stop(&self) -> Result<(), SessionError> {
        self.stream.stop().map_err(SessionError::Stream)
    }

    /// The stream's negotiated format.
    ///
    /// **RT contract:** RT-suitable — returns a stored value.
    #[must_use]
    pub fn format(&self) -> ruviform_audio_core::AudioFormat {
        self.stream.format()
    }
}
