//! `ruviform-ui` — driver-neutral GUI host foundation.
//!
//! - [`driver`]: [`WindowDriver`], [`WindowSpec`] and [`WindowLifecycle`]
//!   for native and headless drivers. The GPUI implementation belongs
//!   to `ruviform-ui-gpui`; no backend types or scripting are required.
//! - [`view`] + [`behavior`]: semantic components, [`view::ViewHost`],
//!   command binding and gestures.
//! - [`dock`] + [`native_slot`]: layout, move/restore and leased
//!   embedding. [`render`] describes separate adjacent native regions.
//! - [`window`] + [`event`]: [`WindowId`], close decisions, multi-window
//!   routing and host ports. Hosts deliver typed [`Event`]s.
//! - [`ipc`]: shared `rvf.ipc.v1` [`Intent`]/[`Event`] envelopes and
//!   error codes. [`service`] + [`runtime`]: [`UiRuntime`] dispatches
//!   services and cancellable jobs for both GUI and CLI.
//! - [`assets`] + [`data`]: [`AssetSource`] and bounded [`DataRegistry`]
//!   reads independent of transport.
//! - [`detect`]: adapter-supplied availability reports.
//! - [`demo`]: headless reference service.
//!
//! ## Dependency layers
//!
//! Extension-layer crate per the architecture baseline (A.2):
//! depends only on Primitives (`ruviform-exec`, `ruviform-rt`) — never
//! on adapters, engines, or application code.
//!
//! ## RT constraints
//!
//! **Non-RT only.** Every type in this crate is UI-thread or
//! job-worker-thread only; nothing here may be called from an RT
//! contract section, and RT paths must never block on UI events, IPC
//! or data pulls.
//!
//! Contract: `f0fccbd03243:docs/designs/issue-384-driver-neutral-gui-contract.md`.

// Public names deliberately echo their module (data::DataSource,
// event::HostEvent) — the `ruviform-exec` precedent.
#![allow(clippy::module_name_repetitions)]

pub mod assets;
pub mod behavior;
pub mod data;
pub mod demo;
pub mod detect;
pub mod dialog;
pub mod dock;
pub mod driver;
pub mod error;
pub mod event;
pub mod host_popup;
pub mod image;
pub mod ipc;
pub mod native_slot;
pub mod render;
pub mod runtime;
pub mod service;
pub mod text_edit;
pub mod view;
pub mod window;

pub use assets::{Asset, AssetSource, MapAssetSource, mime_for, resolve_path};
pub use data::{
    DEFAULT_MAX_CHUNK, DataChunk, DataError, DataRegistry, DataRegistryLimits, DataRequest,
    DataSource, VecDataSource,
};
pub use demo::DemoService;
pub use detect::{BackendReport, BackendState};
pub use dock::{
    Axis, DockChange, DockDestination, DockDrop, DockError, DockEvent, DockExternalAbort,
    DockExternalAborted, DockExternalAuthority, DockExternalCommit, DockExternalCommitted,
    DockExternalDecision, DockExternalFailure, DockExternalMount, DockExternalRelocator,
    DockExternalRequest, DockExternalRollback, DockHostStamp, DockMountReceipt, DockNode,
    DockOperation, DockPath, DockProjection, DockProjectionError, DockRelocationError,
    DockRelocator, DockTarget, DockTree, DockView, DockWorkspace, DropZone, LAYOUT_SCHEMA_VERSION,
    LayoutSnapshot, MonitorHint, MoveReport, MoveToken, RestoredLayout, ValidatedDockDrop,
    ViewInstanceId, ViewLocation, WindowCloseDisposition, WindowGeometry, WindowPlacement,
    WindowSnapshot,
};
pub use driver::{
    Capability, DriverEvent, LogicalPosition, LogicalSize, WindowCapabilities, WindowDriver,
    WindowLifecycle, WindowSpec,
};
pub use error::UiError;
pub use event::{HostEvent, HostHandle};
pub use host_popup::{
    HostPopupAnchor, HostPopupEvent, HostPopupId, HostPopupSpec, PhysicalRect, PopupActivation,
    PopupAnchorPoint, PopupAnchorVisibility, PopupClipPolicy, PopupCloseReason, PopupGravity,
    PopupOffset, PopupOwnerScope, PopupPlacement, PopupPlacementError, PopupPlacementFrame,
    PopupTransientLifecycle, place_host_popup,
};
pub use ipc::{
    ErrorBody, Event, Intent, JobState, LifecycleState, MAX_INTENT_BYTES, SCHEMA_VERSION, codes,
    parse_intent, valid_op,
};
pub use native_slot::{
    LeaseInfo, LeaseResourceResult, LeaseRetirement, LeaseRetirementOutcome, LeaseRetirementReport,
    LogicalRect, NativeSurfaceSlot, SlotCapabilities, SlotError, SlotEvent, SlotGeometry,
    SlotHandoff, SlotLease, SlotMoveError, SlotSpec, SlotState, SlotVisibility, Support,
    SurfaceSlotId, SurfaceSlotRegistry,
};
pub use render::{NativeSurfaceHost, SurfaceId, SurfaceRegion};
pub use runtime::UiRuntime;
pub use service::{CallOutcome, JobContext, JobSpec, OpInfo, Service, ServiceContext};
pub use window::{
    CloseDecision, MonitorInfo, RoutedEvent, WindowConfig, WindowEvent, WindowHandle, WindowId,
};

/// Returns the crate version string.
///
/// **RT contract:** non-RT only.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
