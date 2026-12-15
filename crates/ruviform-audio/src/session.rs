//! Device session: owns the `OutputStream` and wires the RT data
//! callback to the active [`GraphPlan`].

use ruviform_audio_core::device::{
    Device, DeviceError, OutputErrorCallback, OutputStream, OutputStreamConfig,
};
use ruviform_audio_core::{NonFiniteBlockReport, NonFinitePolicy};
use ruviform_rt::RtContext;

use crate::nonfinite_output::{
    DEFAULT_NONFINITE_NOTIFICATION_CAPACITY, TerminalNonFiniteBoundary, TerminalNonFiniteConfig,
    TerminalNonFiniteError,
};
use crate::plan::PlanSwap;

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

fn map_terminal_non_finite_error(error: TerminalNonFiniteError) -> SessionError {
    match error {
        TerminalNonFiniteError::InvalidReplacement => SessionError::InvalidNonFiniteReplacement,
        TerminalNonFiniteError::InvalidNotificationCapacity => {
            SessionError::InvalidNotificationCapacity
        }
        TerminalNonFiniteError::InvalidGeometry => {
            unreachable!("contiguous output preparation has no processor geometry")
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
    non_finite: TerminalNonFiniteBoundary,
}

impl Session {
    /// Opens an output stream with the default non-finite configuration:
    /// propagate, positive-zero replacement, and the default bounded event
    /// capacity. Asynchronous device notifications are ignored; use
    /// [`Self::open_with_non_finite_policy_and_error_callback`] to receive them.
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
    /// enqueue one fixed-size report while capacity remains. Asynchronous
    /// device notifications are ignored by this compatibility constructor.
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
        Self::open_with_non_finite_policy_and_error_callback(
            device,
            config,
            plan,
            non_finite,
            Box::new(|_| {}),
        )
    }

    /// Opens a session with its terminal non-finite policy and stream error callback.
    ///
    /// The callback is passed to the device unchanged. The backend may
    /// call it on its RT-adjacent thread: it must not block, allocate, or panic. It may
    /// publish a bounded notification for non-RT recovery. Notifications
    /// such as `Backend("device_changed")` are not necessarily fatal;
    /// the session neither stops nor rebuilds the stream on receipt.
    ///
    /// **RT contract:** construction is non-RT only; the callback inherits
    /// [`OutputErrorCallback`]'s RT-adjacent contract.
    ///
    /// # Errors
    ///
    /// The same synchronous validation and open failures as
    /// [`Self::open_with_non_finite_policy`].
    pub fn open_with_non_finite_policy_and_error_callback(
        device: &dyn Device,
        config: OutputStreamConfig,
        plan: crate::plan::GraphPlan,
        non_finite: SessionNonFiniteConfig,
        error_callback: OutputErrorCallback,
    ) -> Result<Self, SessionError> {
        let terminal_config = TerminalNonFiniteConfig {
            policy: non_finite.policy,
            replacement: non_finite.replacement,
            notification_capacity: non_finite.notification_capacity,
        };
        let (non_finite_boundary, rt_non_finite) =
            TerminalNonFiniteBoundary::prepare_output(terminal_config)
                .map_err(map_terminal_non_finite_error)?;
        let mut rt_non_finite = Some(rt_non_finite);

        let (swap, rt_plan) = PlanSwap::new(plan);
        let mut rt_plan = Some(rt_plan);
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
                    non_finite.process_output(&mut out, &ctx);
                }
            },
        );
        let stream = device
            .open_output_stream(&config, callback, error_callback)
            .map_err(SessionError::Open)?;
        Ok(Self {
            stream,
            swap,
            non_finite: non_finite_boundary,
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
        self.non_finite.drain_events()
    }

    /// Reads the cumulative non-finite output counters.
    ///
    /// **RT contract:** non-RT only — monitoring accessor.
    #[must_use]
    pub fn non_finite_stats(&self) -> SessionNonFiniteStats {
        let stats = self.non_finite.stats();
        SessionNonFiniteStats {
            affected_blocks: stats.affected_blocks,
            affected_samples: stats.affected_samples,
            dropped_notifications: stats.dropped_notifications,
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
