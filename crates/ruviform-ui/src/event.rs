//! Normalized host events and the host-control port.
//!
//! Wire inputs can enter [`crate::UiRuntime`] as serialized intents;
//! native drivers use [`crate::WindowLifecycle::Action`] directly.

use crate::error::UiError;
use crate::ipc::Event;

/// Normalized UI-thread event delivered to the runtime (non-RT).
#[non_exhaustive]
#[derive(Debug)]
pub enum HostEvent {
    /// The host is ready for typed event delivery.
    Ready,
    /// A serialized `rvf.ipc.v1` intent; parse in the runtime so
    /// the same error and size checks apply to headless callers.
    Message(String),
    /// The window was resized; physical pixels.
    Resized {
        /// Physical pixel width.
        width: u32,
        /// Physical pixel height.
        height: u32,
    },
    /// The window focus state changed.
    Focused(bool),
    /// The window moved to a monitor with a different scale factor.
    ScaleFactorChanged {
        /// New scale factor (for example `1.5` at 150%).
        factor: f64,
    },
    /// The window moved; physical position in virtual-desktop
    /// coordinates (Issue #181).
    Moved {
        /// Physical x position.
        x: i32,
        /// Physical y position.
        y: i32,
    },
    /// The user or OS requested the window to close.
    ///
    /// Single-window path (`UiRuntime::handle`): the
    /// host exits its run loop after delivering this event (v1: no
    /// veto). Multi-window path
    /// ([`crate::window`]): this is a veto-able request answered via
    /// `WindowHandle::respond_close` — it neither destroys the window
    /// by itself nor cancels jobs nor exits the loop.
    CloseRequested,
    /// The window was destroyed (Issue #181) — after an
    /// approved close, a programmatic `destroy_window`, or abnormal
    /// backend teardown. This is the terminal event for a
    /// [`crate::window::WindowId`]; the id is retired and never
    /// reused, and further deliveries to it are dropped.
    Destroyed,
    /// Periodic wakeup — the drain
    /// point for job progress mailboxes.
    Tick,
}

/// Port for driving the host back. Implemented by adapters; the UI
/// runtime and services interact only with this trait.
///
/// **RT contract:** non-RT only — called on the UI thread.
pub trait HostHandle {
    /// Delivers a typed event without blocking the host loop.
    fn post_event(&mut self, event: &Event);

    /// Requests a new logical size for the window.
    ///
    /// # Errors
    /// Returns [`UiError::Host`] when the backend rejects the request.
    fn resize(&mut self, width: u32, height: u32) -> Result<(), UiError>;

    /// Requests or releases window focus.
    ///
    /// # Errors
    /// Returns [`UiError::Host`] when the backend rejects the request.
    fn focus(&mut self, focused: bool) -> Result<(), UiError>;

    /// Asks the host to terminate its run loop at the next turn.
    fn request_close(&mut self);
}
