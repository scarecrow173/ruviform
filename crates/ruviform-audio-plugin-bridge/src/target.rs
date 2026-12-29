//! Application-stable parameter targets: [`TargetId`] ↔
//! plugin-local [`ParamId`] bindings with a [`BindingGeneration`]
//! that changes on every rebind.
//!
//! `ParamId` is plugin-local — it is only meaningful for the plugin
//! instance that enumerated it, and it may change across plugin
//! updates or state restores. Consumers therefore address parameters
//! by an application-stable [`TargetId`] and let [`ParamTargetTable`]
//! resolve it to a [`ParamBinding`]. Resolution is explicit:
//!
//! - [`TargetResolution::Resolved`] — a live binding.
//! - [`TargetResolution::Unresolved`] — no binding recorded; any
//!   write request for it is a defined rejection, never a silent
//!   fallback to a wrong parameter.
//! - [`TargetResolution::Defunct`] — a binding exists but the target
//!   failed revalidation (the parameter vanished from enumeration,
//!   or the binding was explicitly invalidated after a plugin
//!   change). Stale state-restore candidates surface here instead of
//!   misapplying values.
//!
//! Generation pinning: consumers that open a control transaction
//! (e.g. a gesture) capture the binding's [`BindingGeneration`] and
//! later re-check it with [`ParamTargetTable::resolve_pin`] — a
//! `None` result means the target was rebound in between and the
//! pinned write must be refused.
//!
//! **RT contract:** non-RT only — the table lives on the control
//! side; the RT path only consumes the resolved [`ParamBinding`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ruviform_graph::NodeId;
use ruviform_media_core::TransportPlan;
use ruviform_plugin_core::MAX_PARAMETER_LINEAGE_IDS;
use ruviform_plugin_core::{
    CapabilityGeneration, EventKind, ParamId, ParamInfo, ParamWriteMeans, ParamWriteRejection,
    ParameterEnumerationStatus, ParameterIdLineage, check_param_write_capability,
};

use crate::control::{InstallPlanError, PluginNodeControl};

/// Application-stable parameter target identifier.
///
/// The value's allocation policy is owned by the consumer —
/// Ruviform only requires stability within a session/persisted
/// project. `Copy` value type.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TargetId(pub u64);

/// Monotonic binding revision: bumped on every (re)bind so a pinned
/// write can detect that the target moved underneath it.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BindingGeneration(pub u64);

impl BindingGeneration {
    /// The next generation value (wrapping at `u64::MAX`).
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// A resolved binding from an application [`TargetId`] to a
/// plugin-local `(node, param)` pair.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ParamBinding {
    /// The application-stable target.
    pub target: TargetId,
    /// The graph node hosting the plugin.
    pub node: NodeId,
    /// The plugin-local parameter id.
    pub param: ParamId,
    /// Revision of this binding — bumped on rebind.
    pub generation: BindingGeneration,
}

/// capability generationに pin された write token。
///
/// tokenは [`ParamTargetTable::bind_with_capability`] だけが発行する。fieldsは
/// 非公開なので、consumerは保持・比較・再利用できるが、bindingやgenerationを
/// 個別に組み替えて forgeできない。`generation`は hostが公開した snapshotを
/// bridgeが観測した値であり、bridge/consumerが新しい epochを mintするものではない。
///
/// **RT contract:** RT-suitable — `Copy` value type。RT event payloadへは入れない。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ParamWriteToken {
    binding: ParamBinding,
    capability_generation: CapabilityGeneration,
}

impl ParamWriteToken {
    /// tokenが pin する target/binding。
    #[must_use]
    pub const fn binding(self) -> ParamBinding {
        self.binding
    }

    /// application-stable target。
    #[must_use]
    pub const fn target(self) -> TargetId {
        self.binding.target
    }

    /// write先の graph node。
    #[must_use]
    pub const fn node(self) -> NodeId {
        self.binding.node
    }

    /// plugin-local parameter id。
    #[must_use]
    pub const fn param(self) -> ParamId {
        self.binding.param
    }

    /// target rebind epoch。capability generationとは独立に進む。
    #[must_use]
    pub const fn binding_generation(self) -> BindingGeneration {
        self.binding.generation
    }

    /// token発行時に host snapshotから観測した capability generation。
    #[must_use]
    pub const fn capability_generation(self) -> CapabilityGeneration {
        self.capability_generation
    }
}

/// target routingそのものの拒否理由。parameter write capabilityの判定前に処理する。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParamRouteRejection {
    /// targetに live bindingがない。
    UnresolvedTarget,
    /// bindingは存在したが revalidation済みの defunct targetである。
    DefunctTarget,
    /// pinされた [`BindingGeneration`] と現在の bindingが一致しない。
    BindingGenerationMismatch,
    /// tokenが保持する `(node, param)` と現在の bindingが一致しない。
    ForeignBinding,
    /// plan中の raw parameter idに対応する production tokenが提示されなかった。
    NoTokenForParam,
}

/// routing errorまたは parameter write rejection。
///
/// routing errorを [`ParamWriteRejection`] の語彙へ潰さず、capability identityの
/// 判定順序を designどおりに保つための wrapperである。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParamWriteValidationError {
    /// target/binding routingの拒否。
    Routing(ParamRouteRejection),
    /// capability-aware parameter writeの拒否。
    Write(ParamWriteRejection),
}

impl core::fmt::Display for ParamWriteValidationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Routing(reason) => write!(f, "param route rejected: {reason:?}"),
            Self::Write(reason) => write!(f, "{reason}"),
        }
    }
}

impl core::error::Error for ParamWriteValidationError {}

/// validated plan install前検査の拒否。
///
/// 最初に検出した eventだけを返す。planは installされない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParamPlanValidationError {
    /// planに `EventKind::ParamValue` がない。MIDI-only planは legacy/unstamped
    /// installを使うか、capability routingの対象外として扱う。
    NoParamEvents,
    /// token群が複数の capability generationへ pin されていた。
    MixedCapabilityGenerations,
    /// 個別 eventの検証に失敗した。
    Event {
        /// plan内の event index。
        event_index: usize,
        /// eventの raw parameter id。
        param: ParamId,
        /// routing/write validationの拒否。
        error: ParamWriteValidationError,
    },
}

impl core::fmt::Display for ParamPlanValidationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoParamEvents => f.write_str("plan contains no parameter events"),
            Self::MixedCapabilityGenerations => {
                f.write_str("plan tokens pin mixed capability generations")
            }
            Self::Event {
                event_index,
                param,
                error,
            } => write!(
                f,
                "parameter event {event_index} (param {}) rejected: {error}",
                param.0
            ),
        }
    }
}

impl core::error::Error for ParamPlanValidationError {}

/// validated plan installの拒否。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InstallValidatedPlanError {
    /// plan install前の capability validationに失敗した。
    Validation(ParamPlanValidationError),
    /// validation成功後の control queue stagingに失敗した。
    Install(InstallPlanError),
}

impl core::fmt::Display for InstallValidatedPlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Validation(error) => write!(f, "{error}"),
            Self::Install(error) => write!(f, "{error}"),
        }
    }
}

impl core::error::Error for InstallValidatedPlanError {}

/// parent-side observed lineageの更新に失敗した理由。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParameterObservationError {
    /// bridgeが観測した distinct parameter idが bounded lineageの上限を超えた。
    /// tombstoneを黙って捨てず、その nodeの capability writeは fail-closedになる。
    LineageLimitExceeded {
        /// 必要となった distinct id数。
        required_entries: usize,
        /// 許可上限。
        max_entries: usize,
    },
}

impl core::fmt::Display for ParameterObservationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::LineageLimitExceeded {
                required_entries,
                max_entries,
            } => write!(
                f,
                "observed parameter lineage requires {required_entries} entries; maximum is {max_entries}"
            ),
        }
    }
}

impl core::error::Error for ParameterObservationError {}

#[derive(Clone, Debug)]
struct ObservedParameterState {
    status: ParameterEnumerationStatus,
    enumerated: BTreeSet<ParamId>,
    lineage_fault: bool,
}

impl ObservedParameterState {
    fn new(status: ParameterEnumerationStatus) -> Self {
        Self {
            status,
            enumerated: BTreeSet::new(),
            lineage_fault: false,
        }
    }

    fn current_generation_for(&self, id: ParamId) -> Option<CapabilityGeneration> {
        let ParameterEnumerationStatus::Current(snapshot) = &self.status else {
            return None;
        };
        (!self.lineage_fault && snapshot.params().iter().any(|row| row.id == id))
            .then_some(snapshot.generation())
    }

    fn classify(&self, id: ParamId) -> ParameterIdLineage {
        if self.current_generation_for(id).is_some() {
            ParameterIdLineage::Current
        } else if self.enumerated.contains(&id) {
            ParameterIdLineage::Removed
        } else {
            ParameterIdLineage::NeverEnumerated
        }
    }

    fn replace_status(
        &mut self,
        status: ParameterEnumerationStatus,
    ) -> Result<(), ParameterObservationError> {
        if let ParameterEnumerationStatus::Current(snapshot) = &status {
            let mut enumerated = self.enumerated.clone();
            for row in snapshot.params() {
                enumerated.insert(row.id);
            }
            if enumerated.len() > MAX_PARAMETER_LINEAGE_IDS {
                self.lineage_fault = true;
                self.status = status;
                return Err(ParameterObservationError::LineageLimitExceeded {
                    required_entries: enumerated.len(),
                    max_entries: MAX_PARAMETER_LINEAGE_IDS,
                });
            }
            self.enumerated = enumerated;
        }
        self.status = status;
        Ok(())
    }
}

/// The outcome of resolving a [`TargetId`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TargetResolution {
    /// A live binding.
    Resolved(ParamBinding),
    /// No binding is recorded for the target.
    Unresolved,
    /// A binding exists but failed revalidation — the parameter is
    /// no longer enumerated or the binding was invalidated. Writes
    /// must be refused, not redirected.
    Defunct,
}

/// Non-RT binding table: `TargetId` → `ParamBinding` with generation
/// tracking and revalidation against the current parameter
/// enumeration.
///
/// # Examples
///
/// ```
/// use ruviform_audio_plugin_bridge::{ParamTargetTable, TargetId, TargetResolution};
/// use ruviform_graph::{GraphBuilder, NodeDef, NodeKind};
/// use ruviform_plugin_core::{ParamFlags, ParamId, ParamInfo};
///
/// const PARAMS: [ParamInfo; 1] = [ParamInfo {
///     id: ParamId(3),
///     name: "Gain",
///     unit: "",
///     min_value: 0.0,
///     max_value: 1.0,
///     default_value: 0.0,
///     flags: ParamFlags::AUTOMATABLE,
/// }];
/// let mut builder = GraphBuilder::new();
/// let (node, _) = builder.add_node(&NodeDef {
///     kind: NodeKind::Processor,
///     ports: Vec::new(),
/// });
/// let mut table = ParamTargetTable::new();
/// let binding = table.bind(TargetId(1), node, ParamId(3), &PARAMS).unwrap();
/// assert!(matches!(
///     table.resolve(TargetId(1)),
///     TargetResolution::Resolved(_)
/// ));
/// assert!(matches!(
///     table.resolve(TargetId(9)),
///     TargetResolution::Unresolved
/// ));
/// assert!(table.bind(TargetId(2), node, ParamId(9), &PARAMS).is_err());
/// # let _ = binding;
/// ```
#[derive(Debug, Default)]
pub struct ParamTargetTable {
    bindings: BTreeMap<TargetId, ParamBinding>,
    defunct: BTreeMap<TargetId, ParamBinding>,
    capabilities: BTreeMap<TargetId, CapabilityGeneration>,
    observed: BTreeMap<NodeId, ObservedParameterState>,
    next_generation: u64,
}

impl ParamTargetTable {
    /// An empty table.
    ///
    /// **RT contract:** non-RT — allocation-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bindings: BTreeMap::new(),
            defunct: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            observed: BTreeMap::new(),
            next_generation: 0,
        }
    }

    /// Binds `target` to `(node, param)` — bumps the binding
    /// generation even when the mapping is unchanged so pinned
    /// writers always observe the rebind.
    ///
    /// **legacy/static discovery API:** このAPIは static または pre-attach discoveryの
    /// `&[ParamInfo]` だけを見る移行用 surfaceである。capability generationを持たず、
    /// dynamic removal safetyの証拠に使ってはいけない。post-attach production write pathでは
    /// [`Self::sync_parameter_status`] と [`Self::bind_with_capability`] を使う。
    ///
    /// # Errors
    ///
    /// [`ParamWriteRejection::UnknownParam`] when `params` does not
    /// enumerate `param` — a binding to a parameter the plugin does
    /// not expose is refused up front.
    pub fn bind(
        &mut self,
        target: TargetId,
        node: NodeId,
        param: ParamId,
        params: &[ParamInfo],
    ) -> Result<ParamBinding, ParamWriteRejection> {
        if !params.iter().any(|info| info.id == param) {
            return Err(ParamWriteRejection::UnknownParam);
        }
        self.next_generation = self.next_generation.wrapping_add(1);
        let binding = ParamBinding {
            target,
            node,
            param,
            generation: BindingGeneration(self.next_generation),
        };
        self.bindings.insert(target, binding);
        self.defunct.remove(&target);
        self.capabilities.remove(&target);
        Ok(binding)
    }

    fn insert_capability_binding(
        &mut self,
        target: TargetId,
        node: NodeId,
        param: ParamId,
        capability_generation: CapabilityGeneration,
    ) -> ParamWriteToken {
        self.next_generation = self.next_generation.wrapping_add(1);
        let binding = ParamBinding {
            target,
            node,
            param,
            generation: BindingGeneration(self.next_generation),
        };
        self.bindings.insert(target, binding);
        self.defunct.remove(&target);
        self.capabilities.insert(target, capability_generation);
        ParamWriteToken {
            binding,
            capability_generation,
        }
    }

    /// hostが返した snapshot/statusを node単位の control-plane stateへ接続し、
    /// structural invalidationを RT側の atomic epochへも伝搬する。
    ///
    /// `Invalidated { last_generation, .. }` を観測した場合、このメソッドは
    /// `control`経由で `last_generation` 以下に stampされた planの param eventを
    /// RT適用対象から外す。伝搬は bounded control messageではなく shared atomic epochで行い、
    /// RT側は atomic loadと整数比較だけを行う。status自体の保存と lineage更新は non-RTである。
    ///
    /// lineage上限を超えた場合は errorを返し、その nodeの capability writeは fail-closedになる。
    /// tombstoneを捨てて [`ParamWriteRejection::UnknownParam`] へ退化させない。
    ///
    /// # Errors
    ///
    /// [`ParameterObservationError::LineageLimitExceeded`] を返す。
    pub fn sync_parameter_status(
        &mut self,
        node: NodeId,
        status: ParameterEnumerationStatus,
        control: &PluginNodeControl,
    ) -> Result<(), ParameterObservationError> {
        if let ParameterEnumerationStatus::Invalidated {
            last_generation, ..
        } = status
        {
            control.invalidate_parameter_capability(last_generation);
        }
        self.update_parameter_status(node, status)
    }

    pub(crate) fn update_parameter_status(
        &mut self,
        node: NodeId,
        status: ParameterEnumerationStatus,
    ) -> Result<(), ParameterObservationError> {
        if let Some(state) = self.observed.get_mut(&node) {
            state.replace_status(status)
        } else {
            let mut state = ObservedParameterState::new(ParameterEnumerationStatus::Unknown);
            let result = state.replace_status(status);
            self.observed.insert(node, state);
            result
        }
    }

    /// nodeについて bridgeが最後に観測した host status。未観測なら `None`。
    #[must_use]
    pub fn parameter_status(&self, node: NodeId) -> Option<&ParameterEnumerationStatus> {
        self.observed.get(&node).map(|state| &state.status)
    }

    /// production capability snapshotに基づいて targetを bindし、generation付き tokenを発行する。
    ///
    /// 現在 statusが `Current` で、idが現在 rowsに存在する場合だけ成功する。`Invalidated`、
    /// `Unsupported`、`Unknown`、lineage faultでは bindしない。name類似や index類似による
    /// 自動再bindは行わない。
    ///
    /// # Errors
    ///
    /// unknown/removed/stale/fail-closed状態に応じた [`ParamWriteRejection`]。
    pub fn bind_with_capability(
        &mut self,
        target: TargetId,
        node: NodeId,
        param: ParamId,
    ) -> Result<ParamWriteToken, ParamWriteRejection> {
        let unknown = ParameterEnumerationStatus::Unknown;
        let Some(state) = self.observed.get(&node) else {
            return Err(ParamWriteRejection::CapabilityGenerationMismatch);
        };
        if state.lineage_fault {
            return Err(ParamWriteRejection::CapabilityGenerationMismatch);
        }
        let status = &state.status;
        let status = if matches!(status, ParameterEnumerationStatus::Unknown) {
            &unknown
        } else {
            status
        };
        let ParameterEnumerationStatus::Current(snapshot) = status else {
            return Err(ParamWriteRejection::CapabilityGenerationMismatch);
        };
        let generation = snapshot.generation();
        let lineage = state.classify(param);
        if matches!(lineage, ParameterIdLineage::NeverEnumerated) {
            return Err(ParamWriteRejection::UnknownParam);
        }
        if !snapshot.params().iter().any(|row| row.id == param) {
            return Err(ParamWriteRejection::ParamRemoved);
        }
        Ok(self.insert_capability_binding(target, node, param, generation))
    }

    /// live bindingに対応する capability tokenを返す。legacy static bindingには `None`。
    #[must_use]
    pub fn resolve_token(&self, target: TargetId) -> Option<ParamWriteToken> {
        let TargetResolution::Resolved(binding) = self.resolve(target) else {
            return None;
        };
        self.capabilities
            .get(&target)
            .copied()
            .map(|capability_generation| ParamWriteToken {
                binding,
                capability_generation,
            })
    }

    /// tokenの routingと capability identityを現在状態へ照合する。
    ///
    /// 判定は routingを先に行い、その後 plugin-coreの authoritative helperへ委譲する。
    ///
    /// # Errors
    ///
    /// routing errorまたは typed parameter write rejection。
    pub fn validate_token_write(
        &self,
        token: ParamWriteToken,
        means: ParamWriteMeans,
    ) -> Result<(), ParamWriteValidationError> {
        let current = match self.resolve(token.target()) {
            TargetResolution::Resolved(binding) => binding,
            TargetResolution::Unresolved => {
                return Err(ParamWriteValidationError::Routing(
                    ParamRouteRejection::UnresolvedTarget,
                ));
            }
            TargetResolution::Defunct => {
                return Err(ParamWriteValidationError::Routing(
                    ParamRouteRejection::DefunctTarget,
                ));
            }
        };
        if current.generation != token.binding_generation() {
            return Err(ParamWriteValidationError::Routing(
                ParamRouteRejection::BindingGenerationMismatch,
            ));
        }
        if current.node != token.node() || current.param != token.param() {
            return Err(ParamWriteValidationError::Routing(
                ParamRouteRejection::ForeignBinding,
            ));
        }
        let unknown = ParameterEnumerationStatus::Unknown;
        let state = self.observed.get(&token.node());
        if state.is_some_and(|state| state.lineage_fault) {
            return Err(ParamWriteValidationError::Write(
                ParamWriteRejection::CapabilityGenerationMismatch,
            ));
        }
        let status = state.map_or(&unknown, |state| &state.status);
        let lineage = state.map_or(ParameterIdLineage::NeverEnumerated, |state| {
            state.classify(token.param())
        });
        check_param_write_capability(
            status,
            lineage,
            token.param(),
            token.capability_generation(),
            means,
        )
        .map_err(ParamWriteValidationError::Write)
    }

    /// capability-aware revalidation。現在 generationと idの両方が残る場合だけ liveを維持する。
    /// legacy tokenなし bindingは dynamic safety evidenceを持たないため defunctへ移す。
    pub fn revalidate_capability(&mut self, target: TargetId) -> bool {
        let Some(binding) = self.bindings.get(&target).copied() else {
            return false;
        };
        if let Some(state) = self.observed.get(&binding.node)
            && let Some(generation) = state.current_generation_for(binding.param)
            && self.capabilities.get(&target) == Some(&generation)
        {
            return true;
        }
        self.bindings.remove(&target);
        self.capabilities.remove(&target);
        self.defunct.insert(target, binding);
        false
    }

    /// plan中の `EventKind::ParamValue` を install前に検査し、検証済み stampを返す。
    ///
    /// 各 raw idに対応する tokenを `tokens`から引き、routing、parent-side lineage、
    /// status、generation、flags/meansを plugin-core helperで検証する。`EventKind` payloadは
    /// 変更しない。scan自体は non-RT限定である。
    ///
    /// # Errors
    ///
    /// stale/invalidated/unknown/removed generationまたは routing errorを含む planに対して
    /// [`ParamPlanValidationError`] を返す。
    pub fn validate_plan(
        &self,
        node: NodeId,
        plan: &TransportPlan<EventKind>,
        tokens: &[ParamWriteToken],
    ) -> Result<CapabilityGeneration, ParamPlanValidationError> {
        let mut stamp = None;
        let mut saw_param = false;
        for (event_index, event) in plan.events.iter().enumerate() {
            let EventKind::ParamValue(param_event) = event.payload else {
                continue;
            };
            saw_param = true;
            let param = param_event.param_id;
            let Some(token) = tokens
                .iter()
                .copied()
                .find(|token| token.node() == node && token.param() == param)
            else {
                return Err(ParamPlanValidationError::Event {
                    event_index,
                    param,
                    error: ParamWriteValidationError::Routing(ParamRouteRejection::NoTokenForParam),
                });
            };
            if let Err(error) = self.validate_token_write(token, ParamWriteMeans::TimedEvent) {
                return Err(ParamPlanValidationError::Event {
                    event_index,
                    param,
                    error,
                });
            }
            match stamp {
                None => stamp = Some(token.capability_generation()),
                Some(existing) if existing == token.capability_generation() => {}
                Some(_) => return Err(ParamPlanValidationError::MixedCapabilityGenerations),
            }
        }
        if !saw_param {
            return Err(ParamPlanValidationError::NoParamEvents);
        }
        stamp.ok_or(ParamPlanValidationError::NoParamEvents)
    }

    /// planを検査し、成功した場合だけ stamped installとして control queueへstageする。
    ///
    /// これが production parameter write pathの正規入口である。無印
    /// [`PluginNodeControl::install_plan`] は unstamped/legacyであり、dynamic parameter
    /// safetyの証拠に使わない。
    ///
    /// # Errors
    ///
    /// validation errorまたは control staging error。
    pub fn install_validated_plan(
        &self,
        control: &mut PluginNodeControl,
        node: NodeId,
        plan: Arc<TransportPlan<EventKind>>,
        due_frames: u64,
        tokens: &[ParamWriteToken],
    ) -> Result<CapabilityGeneration, InstallValidatedPlanError> {
        let stamp = self
            .validate_plan(node, &plan, tokens)
            .map_err(InstallValidatedPlanError::Validation)?;
        control
            .install_plan_stamped(plan, due_frames, stamp)
            .map_err(InstallValidatedPlanError::Install)?;
        Ok(stamp)
    }

    /// Removes the binding; `true` when one existed.
    ///
    /// **RT contract:** non-RT — map operation.
    pub fn unbind(&mut self, target: TargetId) -> bool {
        self.defunct.remove(&target);
        self.capabilities.remove(&target);
        self.bindings.remove(&target).is_some()
    }

    /// Resolves `target` against the recorded bindings.
    ///
    /// **RT contract:** non-RT — map lookup.
    #[must_use]
    pub fn resolve(&self, target: TargetId) -> TargetResolution {
        if self.bindings.contains_key(&target) {
            TargetResolution::Resolved(self.bindings[&target])
        } else if self.defunct.contains_key(&target) {
            TargetResolution::Defunct
        } else {
            TargetResolution::Unresolved
        }
    }

    /// Resolves `target` only when its live generation still equals
    /// `pinned` — `None` means the target was rebound after the pin
    /// was taken and the write must be refused (defined rejection),
    /// not applied to the moved binding.
    ///
    /// **RT contract:** non-RT — map lookup.
    #[must_use]
    pub fn resolve_pin(&self, target: TargetId, pinned: BindingGeneration) -> Option<ParamBinding> {
        match self.resolve(target) {
            TargetResolution::Resolved(binding) if binding.generation == pinned => Some(binding),
            _ => None,
        }
    }

    /// Revalidates the binding for `target` against the plugin's
    /// current enumeration: a parameter that vanished flips the
    /// binding to [`TargetResolution::Defunct`] (and returns `false`)
    /// so later resolves refuse writes instead of misapplying them.
    ///
    /// **RT contract:** non-RT — map operation + bounded scan.
    pub fn revalidate(&mut self, target: TargetId, node: NodeId, params: &[ParamInfo]) -> bool {
        let Some(binding) = self.bindings.get(&target).copied() else {
            return false;
        };
        if binding.node == node && params.iter().any(|info| info.id == binding.param) {
            return true;
        }
        self.bindings.remove(&target);
        self.capabilities.remove(&target);
        self.defunct.insert(target, binding);
        false
    }

    /// Marks every binding that points at `node` defunct — the node
    /// was detached or its plugin replaced.
    ///
    /// **RT contract:** non-RT — map operation.
    pub fn invalidate_node(&mut self, node: NodeId) {
        let moved: Vec<TargetId> = self
            .bindings
            .values()
            .filter_map(|binding| (binding.node == node).then_some(binding.target))
            .collect();
        for target in moved {
            if let Some(binding) = self.bindings.remove(&target) {
                self.capabilities.remove(&target);
                self.defunct.insert(target, binding);
            }
        }
    }

    /// Returns the unique target for `(node, param)`. Once the node has
    /// reported parameter status, only bindings pinned to its current
    /// snapshot qualify. Unobserved nodes use static bindings.
    ///
    /// Returns `None` for missing or ambiguous bindings because a
    /// [`ParamEvent`] carries no target identity.
    ///
    /// [`ParamEvent`]: ruviform_plugin_core::ParamEvent
    ///
    /// **RT contract:** non-RT — scans the snapshot and bindings.
    #[must_use]
    pub fn target_for(&self, node: NodeId, param: ParamId) -> Option<TargetId> {
        let generation = match self.observed.get(&node) {
            Some(state) => Some(state.current_generation_for(param)?),
            None => None,
        };
        let mut matches = self.bindings.values().filter(|binding| {
            binding.node == node
                && binding.param == param
                && self.capabilities.get(&binding.target).copied() == generation
        });
        let target = matches.next()?.target;
        matches.next().is_none().then_some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_core::{MediaTime, PlanGeneration, TimeBase, TransportPlanBuilder};
    use ruviform_plugin_core::{
        ParamEvent, ParamFlags, ParamInfoOwned, ParamValue, ParameterGenerationTracker,
        ParameterInvalidationReason, ParameterScanResult,
    };

    fn row(id: u32, name: &str) -> ParamInfoOwned {
        ParamInfoOwned {
            id: ParamId(id),
            name: name.to_owned(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.0,
            flags: ParamFlags::AUTOMATABLE,
            quantization: None,
        }
    }

    fn test_node() -> NodeId {
        let mut builder = ruviform_graph::GraphBuilder::new();
        let (node, _) = builder.add_node(&ruviform_graph::NodeDef {
            kind: ruviform_graph::NodeKind::Processor,
            ports: Vec::new(),
        });
        node
    }

    fn baseline() -> (ParameterGenerationTracker, ParamTargetTable, NodeId) {
        let mut tracker = ParameterGenerationTracker::new();
        tracker
            .publish(vec![row(0, "Gain"), row(1, "Removable")])
            .unwrap();
        let mut table = ParamTargetTable::new();
        let node = test_node();
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        (tracker, table, node)
    }

    fn removal(tracker: &mut ParameterGenerationTracker) {
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
        tracker
            .publish(vec![row(0, "Gain"), row(2, "Removable")])
            .unwrap();
    }

    fn readd(tracker: &mut ParameterGenerationTracker) {
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
        tracker
            .publish(vec![
                row(0, "Gain"),
                row(1, "Removable"),
                row(2, "Removable"),
            ])
            .unwrap();
    }

    fn write_err(table: &ParamTargetTable, token: ParamWriteToken) -> ParamWriteValidationError {
        table
            .validate_token_write(token, ParamWriteMeans::TimedEvent)
            .unwrap_err()
    }

    #[test]
    fn capability_binding_tracks_independent_epochs_and_display_only_refresh() {
        let (mut tracker, mut table, node) = baseline();
        let token = table
            .bind_with_capability(TargetId(1), node, ParamId(1))
            .unwrap();
        assert_eq!(token.binding_generation(), BindingGeneration(1));
        assert_eq!(token.capability_generation().get(), 1);
        assert!(
            table
                .validate_token_write(token, ParamWriteMeans::TimedEvent)
                .is_ok()
        );

        let mut renamed = row(1, "Renamed display");
        renamed.unit = "dB".to_owned();
        tracker.publish(vec![row(0, "Gain"), renamed]).unwrap();
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        let token_after = table.resolve_token(TargetId(1)).unwrap();
        assert_eq!(token_after.capability_generation().get(), 1);
        assert!(
            table
                .validate_token_write(token, ParamWriteMeans::TimedEvent)
                .is_ok()
        );
    }

    #[test]
    fn removed_unknown_readd_and_rebind_are_distinct() {
        let (mut tracker, mut table, node) = baseline();
        assert_eq!(
            table.bind_with_capability(TargetId(9), node, ParamId(99)),
            Err(ParamWriteRejection::UnknownParam)
        );
        let old = table
            .bind_with_capability(TargetId(1), node, ParamId(1))
            .unwrap();

        removal(&mut tracker);
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        assert_eq!(
            write_err(&table, old),
            ParamWriteValidationError::Write(ParamWriteRejection::ParamRemoved)
        );
        assert_eq!(
            table.target_for(node, ParamId(2)),
            None,
            "same-name id 2 must not inherit the old binding"
        );
        assert!(!table.revalidate_capability(TargetId(1)));
        assert!(matches!(
            table.resolve(TargetId(1)),
            TargetResolution::Defunct
        ));

        readd(&mut tracker);
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        assert!(matches!(
            table.resolve(TargetId(1)),
            TargetResolution::Defunct
        ));
        let rebound = table
            .bind_with_capability(TargetId(1), node, ParamId(2))
            .unwrap();
        assert!(rebound.binding_generation() > old.binding_generation());
        assert_eq!(rebound.capability_generation().get(), 3);
        assert!(
            table
                .validate_token_write(rebound, ParamWriteMeans::TimedEvent)
                .is_ok()
        );
    }

    #[test]
    fn same_id_readd_old_token_is_generation_mismatch() {
        let (mut tracker, mut table, node) = baseline();
        let old = table
            .bind_with_capability(TargetId(1), node, ParamId(1))
            .unwrap();
        removal(&mut tracker);
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        readd(&mut tracker);
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        assert_eq!(
            write_err(&table, old),
            ParamWriteValidationError::Write(ParamWriteRejection::CapabilityGenerationMismatch)
        );
    }

    #[test]
    fn reverse_lookup_requires_one_current_target() {
        let (_, mut table, node) = baseline();
        let param = ParamId(1);
        table
            .bind_with_capability(TargetId(30), node, param)
            .unwrap();
        table
            .bind_with_capability(TargetId(20), node, param)
            .unwrap();
        assert_eq!(table.target_for(node, param), None);
        assert!(table.unbind(TargetId(20)));
        assert_eq!(table.target_for(node, param), Some(TargetId(30)));
    }

    #[test]
    fn invalidated_failed_scan_unknown_and_unsupported_are_fail_closed() {
        let (mut tracker, mut table, node) = baseline();
        let token = table
            .bind_with_capability(TargetId(1), node, ParamId(1))
            .unwrap();
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
        assert_eq!(tracker.apply_scan(ParameterScanResult::Failed), Ok(None));
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        assert!(matches!(
            table.parameter_status(node),
            Some(ParameterEnumerationStatus::Invalidated { .. })
        ));
        assert_eq!(table.target_for(node, ParamId(1)), None);
        assert_eq!(
            write_err(&table, token),
            ParamWriteValidationError::Write(ParamWriteRejection::CapabilityGenerationMismatch)
        );

        let unknown_node = test_node();
        assert_eq!(
            table.bind_with_capability(TargetId(2), unknown_node, ParamId(1)),
            Err(ParamWriteRejection::CapabilityGenerationMismatch)
        );
        table
            .update_parameter_status(node, ParameterEnumerationStatus::Unsupported)
            .unwrap();
        assert_eq!(
            table.bind_with_capability(TargetId(3), node, ParamId(1)),
            Err(ParamWriteRejection::CapabilityGenerationMismatch)
        );
    }

    #[test]
    fn plan_validation_accepts_current_and_rejects_stale_before_install() {
        let (mut tracker, mut table, node) = baseline();
        let token = table
            .bind_with_capability(TargetId(1), node, ParamId(1))
            .unwrap();
        let base = TimeBase::sample_rate(48_000).unwrap();
        let mut builder = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1));
        builder
            .event(
                MediaTime::new(64, base),
                0,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(1),
                    value: ParamValue::new(0.5).unwrap(),
                }),
            )
            .unwrap();
        let plan = builder.build();
        assert_eq!(table.validate_plan(node, &plan, &[token]).unwrap().get(), 1);

        removal(&mut tracker);
        table
            .update_parameter_status(node, tracker.status().clone())
            .unwrap();
        assert!(matches!(
            table.validate_plan(node, &plan, &[token]),
            Err(ParamPlanValidationError::Event {
                error: ParamWriteValidationError::Write(ParamWriteRejection::ParamRemoved),
                ..
            })
        ));
    }
}
