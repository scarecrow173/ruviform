//! `ruviform-plugin-core` — the standard-neutral plugin foundation of
//! the Ruviform media foundation: plugin description
//! ([`PluginDescriptor`]), parameter description/value
//! ([`ParamInfo`], [`ParamValue`], [`ParamFlags`], [`ParamId`]),
//! sample-accurate events ([`Event`], [`EventKind`], [`EventList`]),
//! audio bus description ([`BusDescriptor`], [`BusDirection`]), a
//! standard-neutral transport snapshot ([`TransportInfo`]), the common
//! lifecycle state machine ([`Lifecycle`], [`LifecycleState`],
//! [`LifecycleEvent`], [`LifecycleError`]), the audio processing
//! contract ([`PluginProcessor`]) with its borrowed view contract
//! ([`BufferView`], [`BufferViewMut`]) and support types
//! ([`ProcessConfig`], [`ProcessContext`], [`ProcessResult`],
//! [`ProcessStatus`], [`PrepareError`]), plus the NONRT video plugin
//! contract ([`VideoPluginInstance`], [`VideoProcessConfig`]) and its
//! erased registry mirror ([`ErasedVideoPlugin`],
//! [`VideoPluginFactory`], [`erase_video`]), the
//! typed plain-parameter channel ([`PlainParamValue`],
//! [`PlainParamInfo`] and its owned twin [`PlainParamInfoOwned`],
//! borrowed [`PluginDescriptorView`]), the
//! plugin-side instance contracts ([`Plugin`], [`PluginFactory`],
//! [`ErasedPlugin`], [`erase`], [`erase_sendable`], [`HostInput`],
//! [`HostOutput`]), the shared host-boundary vocabulary
//! ([`PluginHandle`], [`GuiHandle`], [`ParentLease`],
//! [`PluginEditorSessionId`], [`ParentSlotLease`], [`HostError`])
//! and the L1 out-of-process wire codec ([`wire`]).
//!
//! Standard-specific types and concepts — CLAP, VST3, and any
//! binding-crate (`clack`, `vst3`, `clap-sys`, …) types — are
//! **non-goals**: nothing here names or wraps a plugin standard. The
//! standard adapters (`ruviform-plugin-clap` / `ruviform-plugin-vst3`)
//! translate standard ABI data into these types and implement/drive
//! [`PluginProcessor`]; they never define a processing contract of
//! their own. The concrete per-channel borrowed views are
//! `ruviform_audio_core::PlanarBufferView` / `PlanarBufferViewMut`
//! (per-channel slice lists) and `ruviform_audio_core::AudioBufferView`
//! / `AudioBufferViewMut` (channel-major slabs) — `process` stays
//! generic over the [`BufferView`] contract so adapters may equally
//! wrap host buffers in their own implementors. Factories that can
//! hand a `Send` instance to a cross-thread RT endpoint opt in via
//! [`PluginFactory::create_sendable`] (default `None`) and box it
//! with [`erase_sendable`]; [`HostError::EndpointUnavailable`] is the
//! local-only rejection for instances that cannot supply one — it
//! never travels the wire.
//!
//! ## Allowed dependency layers
//!
//! Extension layer — Domain foundations (`ruviform-audio-core`,
//! `ruviform-video-core`) + Primitives (`ruviform-media-core`) only. `ruviform-rt` is
//! deliberately *not* a dependency: accepting an `RtContext`
//! capability is deferred to the RT-contract implementation issue, so
//! context arguments are the opaque [`ProcessContext`] instead. Same-
//! and upper-tier dependencies are prohibited.
//!
//! ## RT contract
//!
//! `process` is the RT callback — no alloc/dealloc, blocking, I/O,
//! unbounded waits/retries or unbounded work. `prepare` is the non-RT
//! activation hook. Value types are `Copy` and allocation-free;
//! [`EventList::new`] validates with a bounded scan and never
//! allocates. Per-API guarantees are documented as
//! `**RT contract:**` lines on each item, mirroring the RT ADR rule
//! that the guaranteed scope is defined per API. `rt_`-prefixed tests
//! select the RT contract lane (`mise run test-rt`); they exercise the
//! contract paths but cannot observe allocation — until the Issue #22
//! RT-verification lane exists, no-alloc is a documented contract plus
//! review target.
//!
//! Contract source: `f0fccbd03243:docs/designs/ruviform-architecture-design-baseline.md`
//! (crate table A.2, "プラグインアーキテクチャ"),
//! `f0fccbd03243:docs/adr/plugin-architecture-clap-vst3.md` and
//! `f0fccbd03243:docs/adr/realtime-contract-and-verification-policy.md`.

// Public names deliberately echo their modules
// (`lifecycle::LifecycleState`, `param::ParamInfo`, …) while being
// re-exported flat at the crate root, and as a `publish = false`
// workspace-internal value-type crate this API generally relies on
// literal construction for structs. Additive observability contracts may
// instead mark individual structs `#[non_exhaustive]` when field append
// must remain downstream-compatible. Every public enum carries enum-level
// `#[non_exhaustive]`: exhaustive matching is reserved for
// crate-internal code while external users (sibling crates included)
// get forward compatibility — see
// `f0fccbd03243:docs/adr/public-enum-non-exhaustive-policy.md`.
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::exhaustive_structs)]

mod boundary;
mod bus;
mod control_delivery;
mod control_service;
mod declarations;
mod descriptor;
mod event;
mod fixture_artifact;
mod frame_ring_diagnostics;
mod l1_artifact;
mod lifecycle;
mod merge_order;
mod param;
mod param_snapshot;
mod param_write;
mod plugin;
mod processor;
mod transport;

mod plain_param;
mod transport_bridge;
mod video;
mod video_plugin;

pub mod scan_artifact;
pub mod wire;

pub use wire::{
    FRAME_INDEXED_PCM_COMPLETION_METADATA_ENTRY_BYTES, FRAME_INDEXED_PCM_FRAME_TAG_BYTES,
    FRAME_INDEXED_PCM_SAMPLE_BYTES, FrameIndexedPcmBudget, FrameIndexedPcmBudgetError,
    L1_FRAME_INDEXED_PCM_V1_CONTRACT, L1PcmDeliveryContract,
};

pub use boundary::{
    ClearAspects, DirtyNotice, DirtyNoticeQueue, FailureCause, GuiFocusTarget, GuiHandle,
    GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind,
    GuiPopupKind, GuiRequest, GuiRequestRefusal, GuiRequestVerdict, GuiSize, HostError,
    MAX_DIRTY_EDITS, MAX_PARAM_NOTICES, ParamNotice, ParamNoticeQueue, ParentLease,
    ParentSlotLease, PluginEditorSessionId, PluginHandle, PresetLocation, RescanAspects,
    STATE_CAPTURE_TOKEN_TTL_MS, StateCaptureAgreementCapability, StateCaptureCapability,
    StateCaptureContext, StateCaptureIssuer, StateCaptureMode, StateCaptureOutcome,
    StateCaptureProvenance, StateCaptureResponse, StateCaptureScope, StateCaptureToken,
    stable_state_capture_boundary,
};
pub use bus::{BusDescriptor, BusDirection, BusRole};
pub use control_delivery::{
    ControlChunkCallBounds, ControlChunkCallDelivery, ControlChunkCallScratch,
    ControlChunkDelivery, ControlChunkGrid, ControlChunkPlan, ControlChunkPlanError,
    ControlChunkPriming, ControlDeliveryClass, ControlInterpolation, ControlRateDomain,
    ControlResolveStats, ControlShape, ControlStreamSegment, ParamQuantization,
    ResolvedControlSegment, materialize_control_chunk_call, materialize_control_chunk_priming,
    materialize_control_chunks, resolve_control_segments,
};
pub use control_service::{ControlService, ServiceToken};
pub use declarations::{ActivationFacts, DeclaredTail, ProcessorLatency, TailFact, TailSnapshot};
pub use descriptor::{
    AdapterLoadProvenance, OwnedPluginDescriptor, PluginArtifactIdentity, PluginDescriptor,
    PluginDescriptorView, PluginHostMode, PluginInstanceIdentity, PluginProvenance,
    ProvenanceAuthority, ProvenanceField, sha256_hex,
};
pub use event::{
    Event, EventKind, EventList, MAX_MERGE_SOURCES, MAX_SOLVED_SAME_OFFSET_RUN,
    MERGE_ORDER_SCRATCH_U16_LEN, MergeError, MergeOutcome, ParamEvent, PitchChaseSources,
    merge_call_events, merge_call_events_with_generated_sources,
    merge_call_events_with_pitch_chase, sort_events_by_frame_offset,
};
pub use fixture_artifact::resolve_workspace_fixture_artifact;
pub use frame_ring_diagnostics::{
    FRAME_RING_DIAGNOSTICS_BATCH_CAPACITY, FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY,
    FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1, FrameRingCallObservation,
    FrameRingCompletionObservation, FrameRingCoverage, FrameRingDiagnosticsBatch,
    FrameRingDiagnosticsControl, FrameRingDiagnosticsRecord, FrameRingEndpointIdentity,
    FrameRingOutputObservation, FrameRingTransposeObservation,
};
pub use l1_artifact::{
    AdapterIdentity, AdapterIdentityError, ArtifactSha256, ArtifactSha256Error,
    L1_ADAPTER_IDENTITY_ARG, L1_ARTIFACT_PATH_ARG, L1_ARTIFACT_SHA256_ARG, L1ArtifactLaunch,
    L1ArtifactLaunchParseError, L1GuiCapabilitySource, L1RunnerProtocolContract,
};
pub use lifecycle::{Lifecycle, LifecycleError, LifecycleEvent, LifecycleState};
pub use param::{ParamFlags, ParamId, ParamInfo, ParamValue};
pub use param_snapshot::{
    CapabilityFingerprint, CapabilityGeneration, MAX_PARAMETER_LINEAGE_IDS,
    MAX_PARAMETER_SNAPSHOT_ROWS, ParamInfoOwned, ParameterEnumerationStatus,
    ParameterGenerationTracker, ParameterIdLineage, ParameterInvalidationReason, ParameterLineage,
    ParameterPublication, ParameterPublicationError, ParameterScanResult, ParameterSnapshot,
    ParameterTableValidationError, RESERVED_PARAM_ID, capability_relevant_fingerprint,
    validate_parameter_table,
};
pub use param_write::{
    ParamWriteMeans, ParamWriteRejection, TimedParamEvent, check_param_write,
    check_param_write_capability, check_param_write_for, coalesce_param_events_latest,
};
pub use plain_param::{PlainParamInfo, PlainParamInfoOwned, PlainParamValue};
pub use plugin::{
    AudioFaceFromErased, ControlFaceFromSendErased, ErasedAudioPlugin, ErasedControlPlugin,
    ErasedPlugin, GuiRequestSink, HostInput, HostOutput, Plugin, PluginFactory,
    PluginInstanceFaces, erase, erase_faces, erase_sendable,
};
pub use processor::{
    BufferView, BufferViewMut, EventLossStats, PluginProcessor, PrepareError, ProcessConfig,
    ProcessContext, ProcessResult, ProcessStatus,
};
pub use transport::TransportInfo;
pub use transport_bridge::{
    ChaseStats, build_call_event_list, call_transport_info, calls_for_span, chase_span_events,
    contract_from_process_config,
};
pub use video::{VideoPluginInstance, VideoProcessConfig};
pub use video_plugin::{ErasedVideoPlugin, VideoPluginFactory, erase_video};

/// Returns the crate version string.
///
/// **RT contract:** RT-suitable — pure, allocation-free.
///
/// # Examples
///
/// ```
/// assert_ne!(ruviform_plugin_core::version(), "");
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_audio_core::SampleRate;
    use ruviform_media_core::{MediaTime, TimeBase, TransportStatus};

    /// `rt_` contract tests in this crate's lib test binary measure
    /// against this allocator (`assert_no_alloc::assert_no_alloc`).
    #[cfg(debug_assertions)]
    #[global_allocator]
    static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

    #[test]
    fn version_is_not_empty() {
        assert_ne!(version(), "");
    }

    /// RT contract: lifecycle transitions are pure table lookups —
    /// allocation-free on the process path, including the per-block
    /// `Process` self-loop.
    #[test]
    fn rt_lifecycle_transition_table() {
        let mut lifecycle = Lifecycle::new();
        for event in [
            LifecycleEvent::Initialize,
            LifecycleEvent::Activate,
            LifecycleEvent::StartProcessing,
            LifecycleEvent::Process,
            LifecycleEvent::Process,
            LifecycleEvent::StopProcessing,
            LifecycleEvent::Deactivate,
            LifecycleEvent::Destroy,
        ] {
            lifecycle.transition(event).unwrap();
        }
        assert_eq!(lifecycle.state(), LifecycleState::Destroyed);
    }

    /// RT contract: `EventList::new` is a bounded `O(n)` scan with no
    /// allocation — sorted, bounded events come back as a borrowed
    /// view.
    #[test]
    fn rt_event_list_validation() {
        let events = [
            Event::new(
                0,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(0),
                    value: ParamValue::new(0.5).unwrap(),
                }),
            ),
            Event::new(
                64,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(1),
                    value: ParamValue::new(1.0).unwrap(),
                }),
            ),
        ];
        let list = EventList::new(&events, 128).unwrap();
        assert_eq!(list.len(), 2);
        assert!(EventList::new(&[events[1], events[0]], 128).is_err());
        assert_eq!(EventList::empty(128).len(), 0);
    }

    /// RT contract: normalized ↔ plain parameter mapping is pure math
    /// — no allocation, defined NaN policy (reject non-finite, clamp
    /// finite).
    #[test]
    fn rt_param_value_mapping() {
        const PARAM: ParamInfo = ParamInfo {
            id: ParamId(0),
            name: "Gain",
            unit: "dB",
            min_value: -60.0,
            max_value: 12.0,
            default_value: 0.0,
            flags: ParamFlags::AUTOMATABLE,
        };
        let normalized = PARAM.normalize(-6.0).unwrap();
        assert_eq!(PARAM.denormalize(normalized), -6.0);
        assert!(PARAM.normalize(f64::NAN).is_err());
        assert_eq!(ParamValue::new(-1.0).unwrap(), ParamValue::ZERO);
    }

    /// RT contract: `process` runs against borrowed views with no
    /// copy — writes land in the host-side storage. (The `rt_` filter
    /// cannot observe allocation; the no-alloc guarantee is a
    /// documented contract + review target — see crate docs.)
    #[test]
    fn rt_process_call_with_borrowed_views() {
        struct In<'a>(&'a [&'a [f32]]);
        impl BufferView for In<'_> {
            fn channels(&self) -> usize {
                self.0.len()
            }
            fn frames(&self) -> usize {
                self.0.first().map_or(0, |c| c.len())
            }
            fn channel(&self, index: usize) -> Option<&[f32]> {
                self.0.get(index).copied()
            }
        }
        struct Out<'a>(&'a mut [&'a mut [f32]]);
        impl BufferView for Out<'_> {
            fn channels(&self) -> usize {
                self.0.len()
            }
            fn frames(&self) -> usize {
                self.0.first().map_or(0, |c| c.len())
            }
            fn channel(&self, index: usize) -> Option<&[f32]> {
                self.0.get(index).map(|c| &c[..])
            }
        }
        impl BufferViewMut for Out<'_> {
            fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
                self.0.get_mut(index).map(|c| &mut c[..])
            }
        }
        struct Copy;
        impl PluginProcessor for Copy {
            fn prepare(
                &mut self,
                _config: &ProcessConfig,
                _context: &mut ProcessContext,
            ) -> Result<(), PrepareError> {
                Ok(())
            }
            fn process<I, O>(
                &mut self,
                inputs: &[I],
                outputs: &mut [O],
                events: EventList<'_>,
                _transport: Option<TransportInfo>,
                _context: &mut ProcessContext,
            ) -> ProcessResult
            where
                I: BufferView,
                O: BufferViewMut,
            {
                assert!(events.is_empty());
                if let (Some(i), Some(o)) = (inputs.first(), outputs.first_mut())
                    && let (Some(src), Some(dst)) = (i.channel(0), o.channel_mut(0))
                {
                    dst.copy_from_slice(src);
                }
                ProcessResult::CONTINUE
            }
        }

        let input_data = [1.0_f32, 2.0, 3.0];
        let inputs = [In(&[&input_data[..]])];
        let mut out_data = [0.0_f32; 3];
        let mut slots = [&mut out_data[..]];
        let mut outputs = [Out(&mut slots)];
        let mut context = ProcessContext::new();
        let transport = TransportInfo::new(
            TransportStatus::Playing,
            MediaTime::new(0, TimeBase::sample_rate(48_000).unwrap()),
        );

        let result = Copy.process(
            &inputs,
            &mut outputs,
            EventList::empty(3),
            Some(transport),
            &mut context,
        );
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(out_data, input_data);
    }

    /// RT contract: `TransportInfo` accessors are `const` pure reads —
    /// no musical time, opaque reserve stays zeroed.
    #[test]
    fn rt_transport_snapshot_accessors() {
        let position = MediaTime::new(48_000, TimeBase::COMMON_90K);
        let info = TransportInfo::new(TransportStatus::Playing, position);
        assert_eq!(info.status(), TransportStatus::Playing);
        assert_eq!(info.position(), position);
        assert_eq!(info.loop_range(), None);
        assert_eq!(info.reserved(), [0; 2]);
    }

    #[test]
    fn process_config_and_context_reserved() {
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 1_024).unwrap();
        assert_eq!(config.min_frames(), 1);
        assert_eq!(config.max_frames(), 1_024);
        assert_eq!(config.reserved(), [0; 2]);
        assert_eq!(ProcessContext::new().reserved(), [0; 2]);
    }

    #[test]
    fn frame_indexed_pcm_contract_identity_and_default_are_explicit() {
        assert_eq!(L1_FRAME_INDEXED_PCM_V1_CONTRACT, "l1.frame_indexed_pcm.v1");
        assert_eq!(
            L1PcmDeliveryContract::default(),
            L1PcmDeliveryContract::LegacyBlockCount
        );
        assert_eq!(
            L1PcmDeliveryContract::FrameIndexedPcmV1.as_str(),
            L1_FRAME_INDEXED_PCM_V1_CONTRACT
        );
        assert_ne!(
            L1PcmDeliveryContract::LegacyBlockCount.as_str(),
            L1_FRAME_INDEXED_PCM_V1_CONTRACT
        );
    }

    #[test]
    fn frame_indexed_pcm_budget_algebra_is_bounded() {
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 128).unwrap();
        let budget = FrameIndexedPcmBudget::new(config, 2, 2).unwrap();
        assert_eq!(budget.fixed_latency_frames(), 256);
        assert_eq!(budget.ring_frame_capacity(), 384);
        assert_eq!(budget.max_inflight_blocks(), 3);
        assert_eq!(budget.ring_sample_bytes(), 3_072);
        assert_eq!(budget.frame_validity_bytes(), 3_072);
        assert_eq!(budget.completion_metadata_bytes(), 120);
        assert_eq!(budget.worst_case_bytes(), 6_264);

        let rf1071 = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 8_192).unwrap();
        let budget = FrameIndexedPcmBudget::new(rf1071, 64, 2).unwrap();
        assert_eq!(budget.fixed_latency_frames(), 524_288);
        assert_eq!(budget.ring_frame_capacity(), 532_480);
        assert_eq!(budget.max_inflight_blocks(), 65);
        assert_eq!(budget.ring_sample_bytes(), 4_259_840);
        assert_eq!(budget.frame_validity_bytes(), 4_259_840);
        assert_eq!(budget.completion_metadata_bytes(), 2_600);
        assert_eq!(budget.worst_case_bytes(), 8_522_280);
    }

    #[test]
    fn frame_indexed_pcm_budget_rejects_invalid_inputs() {
        let zero_min = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 0, 128).unwrap();
        assert_eq!(
            FrameIndexedPcmBudget::new(zero_min, 2, 2),
            Err(FrameIndexedPcmBudgetError::InvalidFrameContract)
        );
        let valid = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 128).unwrap();
        assert_eq!(
            FrameIndexedPcmBudget::new(valid, 0, 2),
            Err(FrameIndexedPcmBudgetError::InvalidLookaheadBlocks)
        );
        assert_eq!(
            FrameIndexedPcmBudget::new(valid, 2, 0),
            Err(FrameIndexedPcmBudgetError::InvalidChannels)
        );
        assert_eq!(
            FrameIndexedPcmBudget::new(valid, 2, wire::WIRE_MAX_CHANNELS + 1),
            Err(FrameIndexedPcmBudgetError::InvalidChannels)
        );
    }
}
