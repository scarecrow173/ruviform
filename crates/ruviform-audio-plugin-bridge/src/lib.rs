//! `ruviform-audio-plugin-bridge` — the Issue #196 M4 adapter gluing a
//! hosted plugin instance (non-RT `PluginHost` control / RT
//! `PluginEndpoint` process leg) into the typed multi-bus audio graph.
//!
//! The bridge owns the three seams the layered crates deliberately do
//! not:
//!
//! - **bus → port** — a declared [`BusDescriptor`] table maps onto typed
//!   [`PortDef`]s ([`bus_to_port_def`]) and is cross-checked against the
//!   host's bus report when one is available ([`validate_buses`]).
//! - **logical span → physical call** — [`PluginNode`] embeds a
//!   `TransportScheduler<EventKind>` and turns every `deliverable` span
//!   into a legal `BlockContract` partition of `process` calls with
//!   process-start-relative `EventList`s; undeliverable spans become
//!   silence plus an auditable report.
//! - **lifecycle ownership** — non-RT verbs stay on `PluginHost`; the
//!   node owns the single RT leg; transport control flows over a
//!   bounded SPSC channel via [`PluginNodeControl`]; `Arc` plans are
//!   kept alive by [`PlanVault`] so no plan destructor ever runs on
//!   the RT side.
//!
//! Layer: consumer-side (`利用側層`) — nothing depends on this crate.
//! `ruviform-plugin-host → ruviform-audio` stays a dev-dependency
//! (TA-005).

#![forbid(unsafe_code)]

mod attach;
mod audio_rate;
mod bus;
mod cap;
mod control;
mod control_delivery;
#[doc(hidden)]
pub mod control_delivery_poc;
mod dispatch;
mod factory;
mod input;
mod node;
mod status;
mod target;
mod vault;

pub use attach::{
    AttachConfig, AttachError, AttachOptions, Attached, FrameIndexedPcmAttestation,
    FrameIndexedPcmAttestationError, FrameIndexedPcmAttestationStatus, FrameIndexedPcmEvidenceLane,
    FrameIndexedPcmEvidenceRef, FrameIndexedPcmFallbackZero, FrameIndexedPcmOfflineRenderGeometry,
    FrameIndexedPcmScope, FrameIndexedPcmSurface, L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE,
    MAX_NODE_EVENTS_PER_SPAN, OfflineAttestationStatus, OfflineCaptureMode,
    OfflineCaptureProvenance, OfflineCaptureTokenOutcome, OfflineHostMode,
    OfflineInitialStateSource, OfflinePluginAbi, OfflinePluginArtifact, OfflineRenderAttestation,
    OfflineRenderAttestationError, OfflineRenderCaptureEvidence, OfflineRenderCaptureScope,
    OfflineRenderEvidenceRef, OfflineRenderScope, attach,
    attach_with_frame_indexed_attestation_and_options, attach_with_offline_attestation,
    attach_with_offline_attestation_and_options, attach_with_options,
};
pub use audio_rate::{
    AudioRateAdmission, AudioRateError, AudioRateMode, AudioRateObservation,
    replay_control_chunks_offline,
};
pub use bus::{BusError, bus_to_port_def, role_to_port_role, validate_buses};
pub use cap::{
    AdapterCapability, Backend, CapabilityLevel, FrameIndexedPcmCapability, capability_for,
    frame_indexed_pcm_v1_capability_for,
};
pub use control::{
    CHUNK_MAX_EVENTS_PER_CALL, CHUNK_PLAN_MAX_SEGMENTS, CHUNK_PLAN_VAULT_CAPACITY,
    FrameBaseMismatch, InstallChunkPlanError, InstallPlanError, NodeControl, NodeReport,
    NodeReportBatch, PluginNodeControl, ProcessOutcomeBatch, ProcessOutcomeReport, QueueFull,
    SCHEDULED_GROUP_MAX_ITEMS, SCHEDULED_PLAN_RETENTION_CAPACITY, ScheduledControlError,
    ScheduledControlGroup, ScheduledControlItem, ScheduledControlRejectionKind,
    TransportDiagnosticsBatch, TransportDiagnosticsRecord,
};
pub use control_delivery::{
    ChunkDeliveryCertification, ControlConsent, ControlDegradationPolicy,
    ControlDeliveryCapability, ControlDeliveryRejection, ControlDeliveryRequest,
    ControlDeliveryVerdict, ControlResourceBudget, DomainSupport, DowngradeSet, ErrorBudget,
    RateBudget, certify_chunk_delivery, check_param_write_delivery,
    control_delivery_capability_for, evaluate_control_delivery,
};
pub use dispatch::{DispatchStage, DropReason, ParamDispatchLedger, ParamValueObservation};
pub use factory::PluginNodeFactory;
pub use input::{
    BlockInputStats, INPUT_STAGE_CAPACITY, InputConfig, InputStage, InputStageCounters, InputTx,
    PumpStats,
};
pub use node::{
    MAX_BUSES, MAX_CHANNELS, PLAN_VAULT_CAPACITY, PluginNode, REPORT_CHANNEL_CAPACITY, WindowedIn,
    WindowedOut, buses_from_specs,
};
pub use status::{NodeStatus, NodeStatusSnapshot};
pub use target::{
    BindingGeneration, InstallValidatedPlanError, ParamBinding, ParamPlanValidationError,
    ParamRouteRejection, ParamTargetTable, ParamWriteToken, ParamWriteValidationError,
    ParameterObservationError, TargetId, TargetResolution,
};
pub use vault::{
    CHUNK_PLAN_RETIRE_CAPACITY, ChunkPlanVault, PLAN_RETIRE_CAPACITY, PlanVault,
    PlanVaultInstallRejection,
};

// The host-owned receipt token type is re-exported so control consumers do
// not need a direct dependency edge merely to name the returned value.
pub use ruviform_plugin_host::EndpointDetachToken;
