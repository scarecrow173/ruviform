//! `attach()` — the non-RT seam that validates a declared bus table,
//! cross-checks the host's bus report, mints the RT endpoint and wires
//! up the node + control pair.
//!
//! Invariants the caller must have established first (the host
//! enforces them on `prepare_endpoint`):
//! `Initialize` → `Activate(config)` → `StartProcessing` have already
//! run, so the endpoint attaches against a `Processing` instance.

use std::sync::Arc;

use ruviform_audio::render::TailSpec;
use ruviform_audio::typed::OfflineRenderSupport;
use ruviform_audio_core::midi_input::TimedMidiInput;
use ruviform_media_core::{
    DeliveryPolicy, InBlockTransportSupport, ScheduleBudget, TimeBase, TransportPlan,
};
use ruviform_plugin_core::{
    BusDescriptor, ControlChunkPlan, EventKind, FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY,
    FrameIndexedPcmBudget, FrameRingDiagnosticsRecord, L1PcmDeliveryContract, LifecycleState,
    PluginArtifactIdentity, PluginHostMode, PluginProvenance, ProcessConfig, ProvenanceAuthority,
    ProvenanceField, StateCaptureAgreementCapability, contract_from_process_config,
    stable_state_capture_boundary,
};
use ruviform_plugin_host::{
    BusReport, EndpointAttachOptions, EndpointBounds, HostCommand, HostError, HostReply,
    PluginEndpoint, PluginHandle, PluginHost,
};
use ruviform_rt::{Consumer, Producer, channel};

use crate::bus::{BusError, bus_to_port_def, validate_buses};
use crate::control::{
    NodeControl, NodeReport, PluginNodeControl, PluginNodeDiagnostics, ProcessOutcomeReport,
};
use crate::input::{INPUT_STAGE_CAPACITY, InputConfig, InputStage, InputTx};
use crate::node::{CONTROL_CHANNEL_CAPACITY, PluginNode, REPORT_CHANNEL_CAPACITY};
use crate::status::NodeStatus;
use crate::vault::{CHUNK_PLAN_RETIRE_CAPACITY, PLAN_RETIRE_CAPACITY};
use ruviform_graph::PortDef;

/// 検証対象だった plugin binary/ABI の識別子。
///
/// `Vst3`/`Clap` はその ABI の実バイナリだけを意味し、adapter が形式を
/// 認識できるというだけでは offline render equivalence を意味しない。
/// `RuviformNative` は in-process の Ruviform native fixture/host 経路を
/// 表す。いずれの variant も scope 内の 1 実測系列を識別するのであって、
/// plugin 標準一般へ適用できる宣言ではない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflinePluginAbi {
    /// VST3 ABI の実バイナリ。
    Vst3,
    /// CLAP ABI の実バイナリ。
    Clap,
    /// Ruviform native `Plugin` fixture（real ABI ではない）。
    RuviformNative,
}

/// offline render attestation が属する host mode。
///
/// L0 と L1 は process isolation・lookahead/latency・ordering が異なるため、
/// 一方の実行証拠を他方へ転用しない。現行の real ABI VST3/CLAP adapter は
/// in-process `create_sendable` endpoint を提供しないため、real ABI の
/// positive Verified scope は L1 を前提に設計する。L0 の記述があっても
/// それだけで real ABI L0 endpoint が利用可能とは限らない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineHostMode {
    /// in-process host mode。
    L0,
    /// out-of-process host mode。
    L1,
}

/// attestation が結び付く plugin artifact の識別方法。
///
/// binary hash と fixture version のどちらかを明示し、曖昧な「最新版」や
/// ビルド済み artifact への裸のパスだけを identity に使わない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflinePluginArtifact {
    /// plugin binary 本体の SHA-256（小文字 hex）。
    BinarySha256(String),
    /// test fixture の version/revision（source pin または fixture release id）。
    FixtureVersion(String),
}

impl OfflinePluginArtifact {
    fn is_empty(&self) -> bool {
        match self {
            Self::BinarySha256(value) | Self::FixtureVersion(value) => value.is_empty(),
        }
    }
}

/// offline render の initial state 取得に使った capture mode。
///
/// rf#1072 の `StateCaptureMode` から ephemeral tokenを除いた stable
/// classificationである。`NoCapture` は capability unsupported または
/// capture未実行で、agreement/ad-hoc captureが成立しなかったことを表す。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineCaptureMode {
    /// `BeginStateCapture` で発行された single-use tokenによる Agreed capture。
    Agreed,
    /// agreement tokenを使わない `AdHoc` capture。
    AdHoc,
    /// coordinated/ad-hoc captureを取得していない。
    NoCapture,
}

impl OfflineCaptureMode {
    /// machine-readable evidenceで使う安定な名前。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agreed => "Agreed",
            Self::AdHoc => "AdHoc",
            Self::NoCapture => "NoCapture",
        }
    }
}

/// offline render scopeへ写した capture provenance class。
///
/// 名前は rf#1072 の `StateCaptureProvenance` に揃えるが、ephemeral tokenと
/// lifecycle payloadは含まない。`HostStableBoundary` と `Unverified` は
/// offline `Verified` の positive evidenceへ昇格しない。`NoCapture` は
/// provenanceを構成できなかった入力を表す。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineCaptureProvenance {
    /// agreement protocol が完了した capture。
    VerifiedAgreement,
    /// stable boundaryをhostが観測したが agreement はない。
    HostStableBoundary,
    /// stable boundaryまたは agreement を検証できない。
    Unverified,
    /// capture不能またはcapture未実行で provenance なし。
    NoCapture,
}

impl OfflineCaptureProvenance {
    /// machine-readable evidenceで使う安定な名前。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VerifiedAgreement => "VerifiedAgreement",
            Self::HostStableBoundary => "HostStableBoundary",
            Self::Unverified => "Unverified",
            Self::NoCapture => "NoCapture",
        }
    }
}

/// canonical initial state bytesの出所。
///
/// byte-only `SaveState` は state save/restore capabilityの backward
/// compatibilityであり、coordinated capture provenanceではない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineInitialStateSource {
    /// `CaptureState` の bytesを canonical initial state serializationに使った。
    CoordinatedCapture,
    /// agreementなし `CaptureState` の bytesを使った。
    AdHocCapture,
    /// byte-only `SaveState` の bytesだけを使った。
    ByteOnlySave,
    /// initial state bytesを取得できなかった。
    Unavailable,
}

impl OfflineInitialStateSource {
    /// machine-readable evidenceで使う安定な名前。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CoordinatedCapture => "CoordinatedCapture",
            Self::AdHocCapture => "AdHocCapture",
            Self::ByteOnlySave => "ByteOnlySave",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// offline render verification scopeへ接続する capture provenance。
///
/// ephemeralな agreement tokenそのものや nonce/expiry値は scope identityへ
/// 入れない。ここには measurement/confirmationで同じ意味を保つ stableな
/// capability/mode/provenance class/lifecycle/sourceだけを置く。
#[derive(Clone, Debug, PartialEq)]
pub struct OfflineRenderCaptureScope {
    /// pluginが宣言した agreement hook capability。
    pub capability: StateCaptureAgreementCapability,
    /// initial state取得に使った capture mode。
    pub mode: OfflineCaptureMode,
    /// hostが構成した capture provenance class。
    pub provenance: OfflineCaptureProvenance,
    /// capture時にhostが観測した lifecycle boundary。
    pub lifecycle_boundary: LifecycleState,
    /// canonical initial state bytesの出所。
    pub initial_state_source: OfflineInitialStateSource,
}

/// agreement token protocolの結果分類。
///
/// raw token、generation、nonce、expiry値は含まない。tokenは ephemeral であり、
/// attestation scope identityや再現条件へ混入させない。exact echoと single-use
/// consumeが成功した positive結果だけが `ExactEchoConsumed`。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineCaptureTokenOutcome {
    /// tokenが存在し、exact echo完了後にsingle-use consumeされた。
    ExactEchoConsumed,
    /// pluginのtoken echoが一致しなかった。
    EchoMismatch,
    /// consumed tokenのreuseがrejectされた。
    ReuseRejected,
    /// generation invalidation済みの stale tokenがrejectされた。
    StaleRejected,
    /// nonce/generation/expiry等が一致しないtokenがrejectされた。
    MismatchedRejected,
    /// expired tokenがrejectされた。
    ExpiredRejected,
    /// pluginまたはlayerが agreement capabilityを持たない。
    Unsupported,
    /// tokenを使わない mode。
    NotApplicable,
    /// token protocolを実行していない。
    NotRun,
}

impl OfflineCaptureTokenOutcome {
    /// machine-readable evidenceで使う安定な名前。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExactEchoConsumed => "ExactEchoConsumed",
            Self::EchoMismatch => "EchoMismatch",
            Self::ReuseRejected => "ReuseRejected",
            Self::StaleRejected => "StaleRejected",
            Self::MismatchedRejected => "MismatchedRejected",
            Self::ExpiredRejected => "ExpiredRejected",
            Self::Unsupported => "Unsupported",
            Self::NotApplicable => "NotApplicable",
            Self::NotRun => "NotRun",
        }
    }
}

/// positive evidenceへ添える capture protocol結果。
///
/// artifact/oracle参照だけでは token protocolと byte oracle equivalenceを
/// 判別できないため、ephemeral token値を除いた結果分類を保持する。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineRenderCaptureEvidence {
    /// agreement token protocolの結果。
    pub token_outcome: OfflineCaptureTokenOutcome,
    /// capture bytesが同一stateの `SaveState` byte oracleとbyte-identicalか。
    /// 比較を実行していない、または比較対象を持たない入力は `None`。
    pub save_state_oracle_byte_identical: Option<bool>,
}

/// offline render verification の scope。
///
/// この構造体は「どのインスタンス条件を検証したか」を固定する。特に
/// `process_config` は block contract (`min_frames`/`max_frames`) を含み、
/// `live_input` は live MIDI input leg の有無、`latency_frames` は attach
/// された endpoint が報告した latency を表す。`transport_program_sha256` と
/// `initial_state_sha256` は verification harness が canonical serialization
/// から計算した digest であり、event/parameter timing・transport position・
/// 初期 state の出所を固定する。`tail` は検証時の tail 分類である。
///
/// bridge は ABI・host mode・plugin artifact の provenance をホストから
/// 独立に再証明できない。それらは verification harness が実測対象を
/// scan/load/instantiate した証拠として発行する scope 情報であり、bridge は
/// attach 時に観測可能な幾何条件だけを fail-closed に照合する。
#[derive(Clone, Debug, PartialEq)]
pub struct OfflineRenderScope {
    /// `PluginDescriptor::id`。
    pub plugin_id: String,
    /// `PluginDescriptor::version` または fixture が定める plugin version。
    pub plugin_version: String,
    /// binary hash または fixture version。
    pub artifact: OfflinePluginArtifact,
    /// 検証した plugin ABI。VST3/CLAP 一般へは適用しない。
    pub abi: OfflinePluginAbi,
    /// 検証した host mode。L0/L1 の証拠は互いに転用しない。
    pub host_mode: OfflineHostMode,
    /// adapter/host implementation の revision（commit SHA または同等の pin）。
    pub adapter_revision: String,
    /// consumer-declared bus table（順序を含む）。
    pub buses: Vec<BusDescriptor>,
    /// graph が bind した audio format。
    pub port_format: ruviform_audio_core::AudioFormat,
    /// endpoint attach bounds。
    pub bounds: EndpointBounds,
    /// activated process config（sample rate と block contract）。
    pub process_config: ProcessConfig,
    /// engine frame base（1 tick = 1 frame）。
    pub frame_base: TimeBase,
    /// transport delivery policy。Exact render は通常 `Exact` を要求する。
    pub policy: DeliveryPolicy,
    /// bounded scheduling budget。
    pub budget: ScheduleBudget,
    /// live MIDI input leg の有無。
    pub live_input: bool,
    /// attach された endpoint の latency（frames）。
    pub latency_frames: u32,
    /// canonical initial stateを取得した capture capability/mode/provenance。
    /// ephemeral token値は含まない。
    pub capture: OfflineRenderCaptureScope,
    /// canonical initial state serialization の SHA-256（小文字 hex）。
    /// stateless fixture でも「empty initial state」の canonical digestを使う。
    pub initial_state_sha256: String,
    /// canonical transport/event program serialization の SHA-256（小文字 hex）。
    pub transport_program_sha256: String,
    /// 検証時の tail 分類と長さ。
    pub tail: TailSpec,
}

/// positive verification を裏付ける証跡への参照。
///
/// `artifact` は再実行可能な evidence path/run id、`oracle` は bit-exact
/// oracle または byte/PCM oracle の名前と版を識別する。曖昧な「エラーが
/// なかった」記録を oracle に使わない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineRenderEvidenceRef {
    /// evidence artifact path、run id、または immutable URL。
    pub artifact: String,
    /// 独立 reference oracle の名前と版。
    pub oracle: String,
    /// capture protocolと `SaveState` byte oracle equivalenceの結果。
    pub capture: OfflineRenderCaptureEvidence,
}

/// attestation の検証状態。
///
/// `Verified` だけが scoped offline equivalence を主張する。
/// `Declared`/`NotRun`/`Unsupported`/`Failed` はいずれも `Verified` へ
/// 昇格しない。失敗分類は evidence 側でも Fail/Unsupported/NotRun を区別し、
/// silent skip に潰さない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineAttestationStatus {
    /// scope 内で実行検証に合格した。
    Verified,
    /// 実装または adapter が対応を宣言するが未検証。
    Declared,
    /// 必要な verification が実行されていない。
    NotRun,
    /// 対象の ABI/host mode/adapter では利用できない。
    Unsupported,
    /// verification は実行されたが失敗した。
    Failed,
}

/// scoped offline render attestation。
///
/// この値は verification harness が測定した scope と状態を運ぶ入力であり、
/// bridge が独自に能力を推測する材料ではない。`Verified` の生成には scope と
/// evidence reference の両方が必須である。bridge は attach 幾何条件が一致する
/// `Verified` だけを [`OfflineRenderSupport::Verified`] へ投影し、scope
/// mismatch または未検証入力を昇格させない。
///
/// ただし in-process API は暗号学的な真正性保証ではない。呼び出し側は
/// positive attestation を実際の verification evidence から作らなければ
/// ならず、この型を手組みして実行証拠の代用にしてはならない。
#[derive(Clone, Debug, PartialEq)]
pub struct OfflineRenderAttestation {
    scope: OfflineRenderScope,
    status: OfflineAttestationStatus,
    evidence: Option<OfflineRenderEvidenceRef>,
    detail: String,
    /// Host-local instance token this attestation was measured on.
    /// `None` is deliberately ineligible for `Verified` projection:
    /// same-binary instance reuse must not inherit the measurement.
    instance_identity: Option<String>,
}

/// attestation construction failure。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfflineRenderAttestationError {
    /// scope の必須文字列 field が空。
    MissingScopeField(&'static str),
    /// positive evidence の必須 field が空。
    MissingEvidenceField(&'static str),
    /// non-Verified の分類理由が空。
    MissingDetail,
    /// SHA-256 field が小文字 hex 64 文字ではない。
    InvalidSha256(&'static str),
    /// positive Verified に必要な capture scope provenanceが一致しない。
    InvalidCaptureScope(&'static str),
    /// positive Verified に必要な capture evidence結果が一致しない。
    InvalidCaptureEvidence(&'static str),
}

impl core::fmt::Display for OfflineRenderAttestationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::MissingScopeField(field) => write!(f, "offline scope field {field} is empty"),
            Self::MissingEvidenceField(field) => {
                write!(f, "offline evidence field {field} is empty")
            }
            Self::MissingDetail => f.write_str("non-Verified offline attestation detail is empty"),
            Self::InvalidSha256(field) => {
                write!(
                    f,
                    "offline scope field {field} is not lowercase SHA-256 hex"
                )
            }
            Self::InvalidCaptureScope(field) => {
                write!(
                    f,
                    "offline capture scope field {field} is not verified provenance"
                )
            }
            Self::InvalidCaptureEvidence(field) => {
                write!(
                    f,
                    "offline capture evidence field {field} is not positive verification evidence"
                )
            }
        }
    }
}

impl core::error::Error for OfflineRenderAttestationError {}

impl OfflineRenderAttestation {
    /// positive verification の attestationを作る。
    ///
    /// この constructor は形式検査だけを行い、evidence の実在や内容を検証
    /// しない。実際の `Verified` 発行は real ABI harness（後続 slice）の
    /// 責務である。
    ///
    /// # Errors
    ///
    /// scope の必須文字列が空または SHA-256 field が小文字 hex 64 文字でないか、
    /// evidence の必須文字列が空なら [`OfflineRenderAttestationError`]。
    pub fn verified(
        scope: OfflineRenderScope,
        evidence: OfflineRenderEvidenceRef,
    ) -> Result<Self, OfflineRenderAttestationError> {
        validate_scope(&scope)?;
        validate_evidence_fields(&evidence)?;
        validate_verified_capture(&scope, &evidence)?;
        Ok(Self {
            scope,
            status: OfflineAttestationStatus::Verified,
            evidence: Some(evidence),
            detail: String::new(),
            instance_identity: None,
        })
    }

    /// AC8 crash/timeout matrixのような negative render scaffoldを作る。
    ///
    /// これは positive issuance constructorではない。capture provenanceが
    /// unsupported/byte-onlyな入力でも、production render経路へ到達させる
    /// negative fault-injection scaffoldとして `Verified` statusを保持する。
    /// outcome artifactは provenance不足と `verified_issued=false`を必ず
    /// 記録しなければならず、このconstructorの結果を positive evidenceや
    /// capability昇格の根拠にしてはならない。
    ///
    /// # Errors
    ///
    /// scope/evidenceの形式が不正なら [`OfflineRenderAttestationError`]。
    #[doc(hidden)]
    pub fn verified_negative_scaffold_unchecked(
        scope: OfflineRenderScope,
        evidence: OfflineRenderEvidenceRef,
    ) -> Result<Self, OfflineRenderAttestationError> {
        validate_scope(&scope)?;
        validate_evidence_fields(&evidence)?;
        Ok(Self {
            scope,
            status: OfflineAttestationStatus::Verified,
            evidence: Some(evidence),
            detail: String::new(),
            instance_identity: None,
        })
    }

    /// declared-but-unverified の attestationを作る。
    ///
    /// # Errors
    ///
    /// scope の必須文字列が空または SHA-256 field が小文字 hex 64 文字でないなら
    /// [`OfflineRenderAttestationError`]。
    pub fn declared(scope: OfflineRenderScope) -> Result<Self, OfflineRenderAttestationError> {
        Self::unverified(scope, OfflineAttestationStatus::Declared, String::new())
    }

    /// verification 未実行の attestationを作る。
    ///
    /// # Errors
    ///
    /// scope の必須文字列が空または SHA-256 field が小文字 hex 64 文字でないか、
    /// detail が空なら [`OfflineRenderAttestationError`]。
    pub fn not_run(
        scope: OfflineRenderScope,
        detail: impl Into<String>,
    ) -> Result<Self, OfflineRenderAttestationError> {
        Self::unverified(scope, OfflineAttestationStatus::NotRun, detail.into())
    }

    /// scope が利用不能であることを記録する attestationを作る。
    ///
    /// # Errors
    ///
    /// scope の必須文字列が空または SHA-256 field が小文字 hex 64 文字でないか、
    /// detail が空なら [`OfflineRenderAttestationError`]。
    pub fn unsupported(
        scope: OfflineRenderScope,
        detail: impl Into<String>,
    ) -> Result<Self, OfflineRenderAttestationError> {
        Self::unverified(scope, OfflineAttestationStatus::Unsupported, detail.into())
    }

    /// 実行済み verification の失敗を記録する attestationを作る。
    ///
    /// # Errors
    ///
    /// scope の必須文字列が空または SHA-256 field が小文字 hex 64 文字でないか、
    /// detail が空なら [`OfflineRenderAttestationError`]。
    pub fn failed(
        scope: OfflineRenderScope,
        detail: impl Into<String>,
    ) -> Result<Self, OfflineRenderAttestationError> {
        Self::unverified(scope, OfflineAttestationStatus::Failed, detail.into())
    }

    fn unverified(
        scope: OfflineRenderScope,
        status: OfflineAttestationStatus,
        detail: String,
    ) -> Result<Self, OfflineRenderAttestationError> {
        validate_scope(&scope)?;
        if !matches!(status, OfflineAttestationStatus::Declared) && detail.is_empty() {
            return Err(OfflineRenderAttestationError::MissingDetail);
        }
        Ok(Self {
            scope,
            status,
            evidence: None,
            detail,
            instance_identity: None,
        })
    }

    /// Binds this attestation to the host-local instance token measured
    /// by the verification harness. The token is opaque, process-local
    /// identity evidence — not a cryptographic capability — and is
    /// compared exactly at attach.
    #[must_use]
    pub fn bind_instance(mut self, instance_token: impl Into<String>) -> Self {
        let token = instance_token.into();
        self.instance_identity = (!token.is_empty()).then_some(token);
        self
    }

    /// The host-local instance token this attestation is bound to.
    #[must_use]
    pub fn instance_identity(&self) -> Option<&str> {
        self.instance_identity.as_deref()
    }

    /// 検証 scope。
    #[must_use]
    pub fn scope(&self) -> &OfflineRenderScope {
        &self.scope
    }

    /// 検証状態。
    #[must_use]
    pub const fn status(&self) -> OfflineAttestationStatus {
        self.status
    }

    /// positive evidence reference（`Verified` のときだけ存在する）。
    #[must_use]
    pub fn evidence(&self) -> Option<&OfflineRenderEvidenceRef> {
        self.evidence.as_ref()
    }

    /// non-Verified の理由または失敗分類の補足。
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// runtime render入力から再計算した canonical transport/event program digest
    /// が、この attestation の scope digest と完全一致するかを返す。
    ///
    /// 比較は attach-time projection とは別の runtime gateである。caller は
    /// renderへ渡す実際の transport command、event plan、render geometry、
    /// input parameterから canonical serializationを再計算しなければならない。
    /// 64文字の小文字SHA-256 hexではない入力、または1文字でも異なる入力は
    /// `false`であり、digestが確認できない renderを positive evidenceへ使っては
    /// ならない。このメソッドは digest文字列の一致だけを検査し、canonical
    /// serialization自体の正しさや plugin artifact provenanceを証明しない。
    #[must_use]
    pub fn runtime_transport_program_matches(
        &self,
        runtime_transport_program_sha256: &str,
    ) -> bool {
        is_lower_hex_sha256(runtime_transport_program_sha256)
            && self.scope.transport_program_sha256 == runtime_transport_program_sha256
    }

    fn support_for(
        &self,
        cfg: &AttachConfig,
        endpoint_latency: u32,
        provenance_matches: bool,
    ) -> OfflineRenderSupport {
        let matches = provenance_matches
            && self.scope.buses == cfg.buses
            && self.scope.port_format == cfg.port_format
            && self.scope.bounds == cfg.bounds
            && self.scope.process_config == cfg.process_config
            && self.scope.frame_base == cfg.frame_base
            && self.scope.policy == cfg.policy
            && self.scope.budget == cfg.budget
            && self.scope.live_input == cfg.input.is_some()
            && self.scope.latency_frames == endpoint_latency;
        match self.status {
            OfflineAttestationStatus::Verified if matches => OfflineRenderSupport::Verified,
            OfflineAttestationStatus::Declared if matches => OfflineRenderSupport::Declared,
            _ => OfflineRenderSupport::Unknown,
        }
    }
}

fn validate_evidence_fields(
    evidence: &OfflineRenderEvidenceRef,
) -> Result<(), OfflineRenderAttestationError> {
    if evidence.artifact.is_empty() {
        return Err(OfflineRenderAttestationError::MissingEvidenceField(
            "artifact",
        ));
    }
    if evidence.oracle.is_empty() {
        return Err(OfflineRenderAttestationError::MissingEvidenceField(
            "oracle",
        ));
    }
    Ok(())
}

fn validate_verified_capture(
    scope: &OfflineRenderScope,
    evidence: &OfflineRenderEvidenceRef,
) -> Result<(), OfflineRenderAttestationError> {
    let capture = &scope.capture;
    if capture.capability != StateCaptureAgreementCapability::Declared {
        return Err(OfflineRenderAttestationError::InvalidCaptureScope(
            "capability",
        ));
    }
    if capture.mode != OfflineCaptureMode::Agreed {
        return Err(OfflineRenderAttestationError::InvalidCaptureScope("mode"));
    }
    if capture.provenance != OfflineCaptureProvenance::VerifiedAgreement {
        return Err(OfflineRenderAttestationError::InvalidCaptureScope(
            "provenance",
        ));
    }
    if !stable_state_capture_boundary(capture.lifecycle_boundary) {
        return Err(OfflineRenderAttestationError::InvalidCaptureScope(
            "lifecycle_boundary",
        ));
    }
    if capture.initial_state_source != OfflineInitialStateSource::CoordinatedCapture {
        return Err(OfflineRenderAttestationError::InvalidCaptureScope(
            "initial_state_source",
        ));
    }
    if evidence.capture.token_outcome != OfflineCaptureTokenOutcome::ExactEchoConsumed {
        return Err(OfflineRenderAttestationError::InvalidCaptureEvidence(
            "token_outcome",
        ));
    }
    if evidence.capture.save_state_oracle_byte_identical != Some(true) {
        return Err(OfflineRenderAttestationError::InvalidCaptureEvidence(
            "save_state_oracle_byte_identical",
        ));
    }
    Ok(())
}

fn validate_scope(scope: &OfflineRenderScope) -> Result<(), OfflineRenderAttestationError> {
    for (field, value) in [
        ("plugin_id", scope.plugin_id.as_str()),
        ("plugin_version", scope.plugin_version.as_str()),
        ("adapter_revision", scope.adapter_revision.as_str()),
        ("initial_state_sha256", scope.initial_state_sha256.as_str()),
        (
            "transport_program_sha256",
            scope.transport_program_sha256.as_str(),
        ),
    ] {
        if value.is_empty() {
            return Err(OfflineRenderAttestationError::MissingScopeField(field));
        }
    }
    if scope.artifact.is_empty() {
        return Err(OfflineRenderAttestationError::MissingScopeField("artifact"));
    }
    for (field, value) in [
        ("initial_state_sha256", scope.initial_state_sha256.as_str()),
        (
            "transport_program_sha256",
            scope.transport_program_sha256.as_str(),
        ),
    ] {
        if !is_lower_hex_sha256(value) {
            return Err(OfflineRenderAttestationError::InvalidSha256(field));
        }
    }
    if let OfflinePluginArtifact::BinarySha256(value) = &scope.artifact
        && !is_lower_hex_sha256(value)
    {
        return Err(OfflineRenderAttestationError::InvalidSha256("artifact"));
    }
    Ok(())
}

fn is_lower_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The attestation scope identity reserved for positive frame-indexed PCM
/// delivery evidence. This is deliberately distinct from the rf#1071
/// `OfflineRenderSupport` baseline scope.
pub const L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE: &str = "L1FrameIndexedPcmV1";

/// Attestation states representable in impl-s4.
///
/// `RuntimeVerified` is scoped implementation/runtime evidence only. It is
/// never real ABI evidence and never an rf#1071 offline-equivalence claim.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrameIndexedPcmAttestationStatus {
    /// The contract is declared but implementation/evidence is absent.
    Declared,
    /// Required verification has not run.
    NotRun,
    /// Positive delivery is unsupported in this implementation slice.
    Unsupported,
    /// Verification ran and failed.
    Failed,
    /// Runtime verification measured the exact instance, geometry, evidence
    /// and provenance scope carried by this attestation.
    RuntimeVerified,
}

/// Offline render geometry measured as part of frame-indexed evidence.
///
/// `tail` must agree with `FrameIndexedPcmScope::execution.tail`; keeping it
/// here makes the render geometry self-describing in evidence reports.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameIndexedPcmOfflineRenderGeometry {
    /// First emitted stream frame of the measured range.
    pub range_start: u64,
    /// Half-open emitted range end before tail extension.
    pub range_end: u64,
    /// Tail classification used by the measured render.
    pub tail: TailSpec,
    /// Callback chunk used by the measured render.
    pub callback_chunk: u32,
}

/// The instance/geometry scope of one frame-indexed PCM verification run.
///
/// `execution` carries the shared measured plugin/ABI/host/attach/transport/
/// initial-state dimensions without changing the rf#1071 baseline type. The
/// frame-indexed fields then bind the contract version, host-authoritative
/// budget, host-local instance token and offline render geometry. A positive
/// attestation for one instance must not replay onto another instance that
/// merely has the same latency or budget.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameIndexedPcmScope {
    /// Measured plugin, ABI, host mode, adapter revision, buses, port format,
    /// bounds, process config, frame base, policy, schedule budget, live-input
    /// presence, latency, capture provenance, canonical digests and tail.
    pub execution: OfflineRenderScope,
    /// Opaque host-local instance identity token measured by the harness.
    pub instance_identity: String,
    /// Frame-indexed contract version inside the fixed scope identity.
    pub contract_version: String,
    /// Host-authoritative frame-indexed resource budget measured by the harness.
    pub frame_budget: FrameIndexedPcmBudget,
    /// Offline render range/chunk geometry measured for the scoped evidence.
    pub offline_render: FrameIndexedPcmOfflineRenderGeometry,
}

/// One artifact/oracle pair identifying an independently measured evidence lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameIndexedPcmEvidenceLane {
    /// Immutable evidence artifact path, run id, or URL.
    pub artifact: String,
    /// Independent oracle or checker name plus version.
    pub oracle: String,
}

/// Fallback-zero conditions required for positive frame-indexed evidence.
///
/// Warmup is the contractual excluded interval, not positive output evidence.
/// Every other fallback/loss class must be absent in the measured run. The
/// constructor validates these flags as schema claims; it does not inspect or
/// re-run the evidence artifacts.
#[expect(clippy::struct_excessive_bools)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameIndexedPcmFallbackZero {
    /// Any warmup outcomes are limited to the contractual lookahead exclusion.
    pub warmup_limited_to_contract_exclusion: bool,
    /// No submitted block was dropped.
    pub submit_dropped_zero: bool,
    /// No completion was missing.
    pub missing_zero: bool,
    /// No completion/ring mismatch occurred.
    pub mismatch_zero: bool,
    /// No completion was rejected.
    pub rejected_zero: bool,
    /// No plugin/child result failure occurred.
    pub result_failure_zero: bool,
    /// No process outcome was lost.
    pub outcome_loss_zero: bool,
    /// No detach/return receipt was lost.
    pub receipt_loss_zero: bool,
    /// No post-warmup output was pass-through fallback.
    pub pass_through_after_warmup_zero: bool,
}

/// Evidence references for one scoped frame-indexed verification run.
///
/// The lanes are distinct so a live click-law pass cannot be laundered into a
/// scheduled/offline/RT/formal pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameIndexedPcmEvidenceRef {
    /// Live independent click-law evidence.
    pub live_click_law: FrameIndexedPcmEvidenceLane,
    /// Scheduled-transport independent click-law evidence.
    pub scheduled_click_law: FrameIndexedPcmEvidenceLane,
    /// Offline render oracle evidence.
    pub offline_render: FrameIndexedPcmEvidenceLane,
    /// RT/negative hardening evidence.
    pub rt_negative_hardening: FrameIndexedPcmEvidenceLane,
    /// Formal/model hardening evidence.
    pub formal_hardening: FrameIndexedPcmEvidenceLane,
    /// Fallback-zero conditions measured in those evidence lanes.
    pub fallback_zero: FrameIndexedPcmFallbackZero,
}

/// Construction failure for [`FrameIndexedPcmAttestation`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrameIndexedPcmAttestationError {
    /// A non-`Declared` non-`RuntimeVerified` status requires a non-empty reason.
    MissingDetail,
    /// A required scope string field is empty.
    MissingScopeField(&'static str),
    /// A required evidence string field is empty.
    MissingEvidenceField(&'static str),
    /// A SHA-256 scope field is not lowercase 64-character hex.
    InvalidSha256(&'static str),
    /// A scope field has a contract-invalid value.
    InvalidScopeField(&'static str),
    /// Scope geometry and the host-authoritative budget do not agree.
    InconsistentBudget(&'static str),
    /// Positive evidence does not satisfy a required fallback-zero condition.
    FallbackZeroNotSatisfied(&'static str),
}

impl core::fmt::Display for FrameIndexedPcmAttestationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::MissingDetail => f.write_str("frame-indexed PCM attestation detail is empty"),
            Self::MissingScopeField(field) => {
                write!(f, "frame-indexed PCM scope field {field} is empty")
            }
            Self::MissingEvidenceField(field) => {
                write!(f, "frame-indexed PCM evidence field {field} is empty")
            }
            Self::InvalidSha256(field) => {
                write!(
                    f,
                    "frame-indexed PCM field {field} is not lowercase SHA-256 hex"
                )
            }
            Self::InvalidScopeField(field) => {
                write!(f, "frame-indexed PCM scope field {field} is invalid")
            }
            Self::InconsistentBudget(field) => {
                write!(f, "frame-indexed PCM budget field {field} is inconsistent")
            }
            Self::FallbackZeroNotSatisfied(field) => {
                write!(
                    f,
                    "frame-indexed PCM fallback-zero condition {field} is not satisfied"
                )
            }
        }
    }
}

impl core::error::Error for FrameIndexedPcmAttestationError {}

/// Scoped frame-indexed PCM attestation.
///
/// The positive form binds evidence to one plugin artifact and one host-local
/// instance identity, plus the complete attach/runtime/budget geometry. This
/// type performs schema validation only: it does not inspect evidence files,
/// re-run an oracle, prove real ABI identity, or project into
/// `OfflineRenderSupport`. Actual positive issuance remains zero in impl-s4;
/// synthetic values are useful only for projection plumbing tests.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameIndexedPcmAttestation {
    status: FrameIndexedPcmAttestationStatus,
    detail: String,
    scope: Option<FrameIndexedPcmScope>,
    evidence: Option<FrameIndexedPcmEvidenceRef>,
}

impl FrameIndexedPcmAttestation {
    fn new(
        status: FrameIndexedPcmAttestationStatus,
        detail: impl Into<String>,
    ) -> Result<Self, FrameIndexedPcmAttestationError> {
        let detail = detail.into();
        if matches!(
            status,
            FrameIndexedPcmAttestationStatus::NotRun
                | FrameIndexedPcmAttestationStatus::Unsupported
                | FrameIndexedPcmAttestationStatus::Failed
        ) && detail.is_empty()
        {
            return Err(FrameIndexedPcmAttestationError::MissingDetail);
        }
        Ok(Self {
            status,
            detail,
            scope: None,
            evidence: None,
        })
    }

    /// Contract declared, without support or evidence.
    ///
    /// # Errors
    ///
    /// Infallible in this implementation slice; returns `Result` for constructor symmetry.
    pub fn declared() -> Result<Self, FrameIndexedPcmAttestationError> {
        Self::new(FrameIndexedPcmAttestationStatus::Declared, "")
    }

    /// Runtime verification evidence scoped to one exact plugin instance and
    /// execution geometry. The constructor validates schema shape and internal
    /// consistency only. It does not inspect any plugin binary, evidence
    /// artifact, oracle output, transport program, initial state, or ABI.
    ///
    /// # Errors
    ///
    /// [`FrameIndexedPcmAttestationError`] when required scope/evidence fields
    /// are missing, malformed, internally inconsistent, or fallback-zero
    /// conditions are not satisfied.
    pub fn runtime_verified(
        scope: FrameIndexedPcmScope,
        evidence: FrameIndexedPcmEvidenceRef,
    ) -> Result<Self, FrameIndexedPcmAttestationError> {
        validate_frame_indexed_scope(&scope)?;
        validate_frame_indexed_evidence(&evidence)?;
        let mut attestation = Self::new(FrameIndexedPcmAttestationStatus::RuntimeVerified, "")?;
        attestation.scope = Some(scope);
        attestation.evidence = Some(evidence);
        Ok(attestation)
    }

    /// Verification has not run.
    ///
    /// # Errors
    ///
    /// [`FrameIndexedPcmAttestationError::MissingDetail`] when `detail` is empty.
    pub fn not_run(detail: impl Into<String>) -> Result<Self, FrameIndexedPcmAttestationError> {
        Self::new(FrameIndexedPcmAttestationStatus::NotRun, detail)
    }

    /// Positive delivery is unsupported.
    ///
    /// # Errors
    ///
    /// [`FrameIndexedPcmAttestationError::MissingDetail`] when `detail` is empty.
    pub fn unsupported(detail: impl Into<String>) -> Result<Self, FrameIndexedPcmAttestationError> {
        Self::new(FrameIndexedPcmAttestationStatus::Unsupported, detail)
    }

    /// Verification failed.
    ///
    /// # Errors
    ///
    /// [`FrameIndexedPcmAttestationError::MissingDetail`] when `detail` is empty.
    pub fn failed(detail: impl Into<String>) -> Result<Self, FrameIndexedPcmAttestationError> {
        Self::new(FrameIndexedPcmAttestationStatus::Failed, detail)
    }

    /// The fixed attestation scope identity.
    #[must_use]
    pub const fn scope_identity(&self) -> &'static str {
        L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE
    }

    /// The attestation status.
    #[must_use]
    pub const fn status(&self) -> FrameIndexedPcmAttestationStatus {
        self.status
    }

    /// The full scoped instance/geometry binding, present only for positive.
    #[must_use]
    pub fn scope(&self) -> Option<&FrameIndexedPcmScope> {
        self.scope.as_ref()
    }

    /// The evidence references, present only for positive. Their presence is
    /// schema evidence, not proof that the artifacts exist or passed.
    #[must_use]
    pub fn evidence(&self) -> Option<&FrameIndexedPcmEvidenceRef> {
        self.evidence.as_ref()
    }

    /// The measured endpoint latency scope, present only for positive.
    #[must_use]
    pub fn endpoint_latency_frames(&self) -> Option<u32> {
        self.scope
            .as_ref()
            .map(|scope| scope.frame_budget.fixed_latency_frames())
    }

    /// The measured frame-indexed resource budget scope, present only for positive.
    #[must_use]
    pub fn budget(&self) -> Option<FrameIndexedPcmBudget> {
        self.scope.as_ref().map(|scope| scope.frame_budget)
    }

    /// Exact runtime scope match against an attached endpoint, attach config
    /// and host provenance. Only a `RuntimeVerified` attestation can match;
    /// declaration, non-run, unsupported, failed and every rf#1071 offline
    /// attestation are not frame-indexed positive evidence.
    #[must_use]
    pub fn matches_attach(
        &self,
        cfg: &AttachConfig,
        endpoint: &PluginEndpoint,
        provenance: &PluginProvenance,
    ) -> bool {
        if !matches!(
            self.status,
            FrameIndexedPcmAttestationStatus::RuntimeVerified
        ) || endpoint.pcm_delivery_contract() != L1PcmDeliveryContract::FrameIndexedPcmV1
            || self.evidence.is_none()
        {
            return false;
        }
        let Some(scope) = &self.scope else {
            return false;
        };
        let geometry_matches = scope.execution.buses == cfg.buses
            && scope.execution.port_format == cfg.port_format
            && scope.execution.bounds == cfg.bounds
            && scope.execution.process_config == cfg.process_config
            && scope.execution.frame_base == cfg.frame_base
            && scope.execution.policy == cfg.policy
            && scope.execution.budget == cfg.budget
            && scope.execution.live_input == cfg.input.is_some()
            && scope.frame_budget.fixed_latency_frames() == endpoint.latency_frames()
            && Some(scope.frame_budget) == endpoint.frame_indexed_pcm_budget();
        geometry_matches
            && provenance_matches(
                &scope.execution,
                Some(scope.instance_identity.as_str()),
                provenance,
            )
    }

    /// The status rationale.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

fn validate_frame_indexed_scope(
    scope: &FrameIndexedPcmScope,
) -> Result<(), FrameIndexedPcmAttestationError> {
    validate_scope(&scope.execution).map_err(|error| match error {
        OfflineRenderAttestationError::MissingScopeField(field) => {
            FrameIndexedPcmAttestationError::MissingScopeField(field)
        }
        OfflineRenderAttestationError::InvalidSha256(field) => {
            FrameIndexedPcmAttestationError::InvalidSha256(field)
        }
        _ => FrameIndexedPcmAttestationError::InvalidScopeField("execution"),
    })?;
    if scope.instance_identity.is_empty() {
        return Err(FrameIndexedPcmAttestationError::MissingScopeField(
            "instance_identity",
        ));
    }
    if scope.contract_version.is_empty() {
        return Err(FrameIndexedPcmAttestationError::MissingScopeField(
            "contract_version",
        ));
    }
    if scope.execution.host_mode != OfflineHostMode::L1 {
        return Err(FrameIndexedPcmAttestationError::InvalidScopeField(
            "host_mode",
        ));
    }
    if scope.contract_version != "v1" {
        return Err(FrameIndexedPcmAttestationError::InvalidScopeField(
            "contract_version",
        ));
    }
    if scope.execution.process_config.min_frames() != scope.frame_budget.min_frames() {
        return Err(FrameIndexedPcmAttestationError::InconsistentBudget(
            "min_frames",
        ));
    }
    if scope.execution.process_config.max_frames() != scope.frame_budget.max_frames() {
        return Err(FrameIndexedPcmAttestationError::InconsistentBudget(
            "max_frames",
        ));
    }
    if scope.execution.bounds.channels != scope.frame_budget.channels() {
        return Err(FrameIndexedPcmAttestationError::InconsistentBudget(
            "channels",
        ));
    }
    if scope.execution.latency_frames != scope.frame_budget.fixed_latency_frames() {
        return Err(FrameIndexedPcmAttestationError::InconsistentBudget(
            "fixed_latency_frames",
        ));
    }
    if scope.offline_render.range_start >= scope.offline_render.range_end
        || scope.offline_render.callback_chunk == 0
        || scope.offline_render.tail != scope.execution.tail
    {
        return Err(FrameIndexedPcmAttestationError::InvalidScopeField(
            "offline_render",
        ));
    }
    Ok(())
}

fn validate_frame_indexed_evidence(
    evidence: &FrameIndexedPcmEvidenceRef,
) -> Result<(), FrameIndexedPcmAttestationError> {
    for (artifact_field, oracle_field, lane) in [
        (
            "live_click_law.artifact",
            "live_click_law.oracle",
            &evidence.live_click_law,
        ),
        (
            "scheduled_click_law.artifact",
            "scheduled_click_law.oracle",
            &evidence.scheduled_click_law,
        ),
        (
            "offline_render.artifact",
            "offline_render.oracle",
            &evidence.offline_render,
        ),
        (
            "rt_negative_hardening.artifact",
            "rt_negative_hardening.oracle",
            &evidence.rt_negative_hardening,
        ),
        (
            "formal_hardening.artifact",
            "formal_hardening.oracle",
            &evidence.formal_hardening,
        ),
    ] {
        if lane.artifact.is_empty() {
            return Err(FrameIndexedPcmAttestationError::MissingEvidenceField(
                artifact_field,
            ));
        }
        if lane.oracle.is_empty() {
            return Err(FrameIndexedPcmAttestationError::MissingEvidenceField(
                oracle_field,
            ));
        }
    }
    let zero = evidence.fallback_zero;
    for (field, satisfied) in [
        (
            "warmup_limited_to_contract_exclusion",
            zero.warmup_limited_to_contract_exclusion,
        ),
        ("submit_dropped_zero", zero.submit_dropped_zero),
        ("missing_zero", zero.missing_zero),
        ("mismatch_zero", zero.mismatch_zero),
        ("rejected_zero", zero.rejected_zero),
        ("result_failure_zero", zero.result_failure_zero),
        ("outcome_loss_zero", zero.outcome_loss_zero),
        ("receipt_loss_zero", zero.receipt_loss_zero),
        (
            "pass_through_after_warmup_zero",
            zero.pass_through_after_warmup_zero,
        ),
    ] {
        if !satisfied {
            return Err(FrameIndexedPcmAttestationError::FallbackZeroNotSatisfied(
                field,
            ));
        }
    }
    Ok(())
}

/// Consumer-visible frame-indexed attach surface captured before the RT
/// endpoint moves into the node.
///
/// `budget = None` means no positive frame-indexed endpoint was attached; it
/// never means an unlimited budget. `runtime_verified` is true only when an
/// exact plugin/instance/provenance/evidence/geometry/budget
/// [`FrameIndexedPcmAttestationStatus::RuntimeVerified`] scope matched this
/// endpoint at attach time.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameIndexedPcmSurface {
    pcm_delivery_contract: L1PcmDeliveryContract,
    endpoint_latency_frames: u32,
    budget: Option<FrameIndexedPcmBudget>,
    attestation: Option<FrameIndexedPcmAttestation>,
    runtime_verified: bool,
}

impl FrameIndexedPcmSurface {
    fn new(
        endpoint: &PluginEndpoint,
        cfg: &AttachConfig,
        attestation: Option<FrameIndexedPcmAttestation>,
        provenance: Option<&PluginProvenance>,
    ) -> Self {
        let runtime_verified = attestation
            .as_ref()
            .is_some_and(|a| provenance.is_some_and(|p| a.matches_attach(cfg, endpoint, p)));
        Self {
            pcm_delivery_contract: endpoint.pcm_delivery_contract(),
            endpoint_latency_frames: endpoint.latency_frames(),
            budget: endpoint.frame_indexed_pcm_budget(),
            attestation,
            runtime_verified,
        }
    }

    /// The endpoint PCM delivery contract selected at attach.
    #[must_use]
    pub const fn pcm_delivery_contract(&self) -> L1PcmDeliveryContract {
        self.pcm_delivery_contract
    }

    /// The latency the node/render path must use for this endpoint.
    #[must_use]
    pub const fn endpoint_latency_frames(&self) -> u32 {
        self.endpoint_latency_frames
    }

    /// The finite host-authoritative budget for a positive frame-indexed
    /// endpoint; `None` for every legacy/non-frame-indexed endpoint.
    #[must_use]
    pub const fn budget(&self) -> Option<FrameIndexedPcmBudget> {
        self.budget
    }

    /// The scoped frame-indexed attestation supplied at attach, if any.
    #[must_use]
    pub fn attestation(&self) -> Option<&FrameIndexedPcmAttestation> {
        self.attestation.as_ref()
    }

    /// Whether exact runtime verification scope matched this endpoint.
    #[must_use]
    pub const fn runtime_verified(&self) -> bool {
        self.runtime_verified
    }
}

/// Additive attach-time options.
///
/// The private fields keep this options surface extensible without changing
/// `AttachConfig` literals or legacy callers. The default is exactly the
/// legacy endpoint behavior.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct AttachOptions {
    endpoint: EndpointAttachOptions,
}

impl AttachOptions {
    /// Legacy block-count PCM delivery — the existing default.
    #[must_use]
    pub const fn legacy() -> Self {
        Self {
            endpoint: EndpointAttachOptions::legacy(),
        }
    }

    /// Requests `l1.frame_indexed_pcm.v1` on the endpoint attach.
    #[must_use]
    pub const fn frame_indexed_pcm_v1() -> Self {
        Self {
            endpoint: EndpointAttachOptions::frame_indexed_pcm_v1(),
        }
    }

    /// The endpoint attach options selected by this bridge attach.
    #[must_use]
    pub const fn endpoint_options(self) -> EndpointAttachOptions {
        self.endpoint
    }
}

/// Maximum per-span scheduled/live event budget the RT node accepts.
/// Larger values are rejected at attach rather than consumed as an
/// arbitrary unbounded linear cost in the audio callback. With the
/// fixed ledger/chase/chunk bounds this caps the node's default merge
/// union at 6,688 events; measured linear merge cost remains a small
/// fraction of a 128-frame 48 kHz callback budget.
pub const MAX_NODE_EVENTS_PER_SPAN: u32 = 1024;

/// Everything `attach` needs to mint a [`PluginNode`].
#[derive(Clone, Debug)]
pub struct AttachConfig {
    /// The consumer-declared bus table — the exact `process` array
    /// order (inputs and outputs may interleave; the node preserves
    /// per-direction declaration order against `NodeIo` port index).
    pub buses: Vec<BusDescriptor>,
    /// The audio format the graph binds on every port — the descriptor
    /// supplies the layout; `sample_rate`/`sample_format` come from
    /// the graph's format.
    pub port_format: ruviform_audio_core::AudioFormat,
    /// Endpoint attach bounds — `max_frames` must be `>=`
    /// `process_config.max_frames`; every declared bus's channel count
    /// must be `<= bounds.channels`.
    pub bounds: EndpointBounds,
    /// The activated `ProcessConfig` — source of the `BlockContract`
    /// (`min_frames`/`max_frames`) the node's physical calls obey.
    pub process_config: ProcessConfig,
    /// Engine frame base (one tick = one frame).
    pub frame_base: TimeBase,
    /// Exact vs Degraded delivery policy.
    pub policy: DeliveryPolicy,
    /// Bounded-work budgets.
    pub budget: ScheduleBudget,
    /// Enables the live-MIDI input leg: the node gains an
    /// [`InputStage`] fed through a bounded channel whose non-RT
    /// producer half comes back as [`Attached::input_tx`].
    /// `None` — no input path (plan/chase/release still run).
    pub input: Option<InputConfig>,
}

/// What `attach` returns: the RT node, its non-RT control twin and the
/// typed port declarations for the graph `NodeDef`.
pub struct Attached {
    /// The RT-side node — move into the graph via the factory.
    pub node: PluginNode,
    /// The non-RT control handle.
    pub control: PluginNodeControl,
    /// `PortDef`s in `buses` declaration order — build the graph node
    /// spec with exactly these (index = same-direction bus ordinal).
    pub ports: Vec<PortDef>,
    /// The non-RT pump half of the input leg — `Some` only when
    /// [`AttachConfig::input`] enabled it. Drive it once per engine
    /// block (or faster) with [`InputTx::pump`] against an open
    /// `MidiInput`.
    pub input_tx: Option<InputTx>,
    /// Consumer-visible frame-indexed PCM contract/budget/attestation
    /// surface captured before endpoint ownership moved into the RT node.
    pub frame_indexed_pcm: FrameIndexedPcmSurface,
}

/// Defined attach failure.
#[non_exhaustive]
#[derive(Debug)]
pub enum AttachError {
    /// The declared/reported bus tables disagree or are malformed.
    Bus(BusError),
    /// A declared bus's channel count exceeds `bounds.channels`, or
    /// `bounds.max_frames < process_config.max_frames`.
    BoundsMismatch,
    /// `AttachConfig::input.channel_capacity` is `0` or exceeds
    /// [`INPUT_STAGE_CAPACITY`].
    InputConfig,
    /// `AttachConfig::budget.max_events_per_span` exceeds
    /// [`MAX_NODE_EVENTS_PER_SPAN`].
    BudgetConfig,
    /// The host rejected (`prepare_endpoint` / `buses`).
    Host(HostError),
}

impl core::fmt::Display for AttachError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Bus(e) => write!(f, "bus table invalid: {e}"),
            Self::BoundsMismatch => f.write_str("endpoint bounds incompatible with config/buses"),
            Self::InputConfig => f.write_str("input channel capacity out of range"),
            Self::BudgetConfig => f.write_str("transport event budget exceeds the RT node bound"),
            Self::Host(e) => write!(f, "host error: {e}"),
        }
    }
}

impl core::error::Error for AttachError {}

/// Validates the bus table (against the host report when the layer can
/// produce one — `Unavailable` is recorded as *unverified*, not an
/// error), mints the endpoint, and returns the node/control/ports
/// triple.
///
/// **RT contract:** non-RT only.
///
/// # Errors
///
/// [`AttachError::Bus`], [`AttachError::BoundsMismatch`],
/// [`AttachError::InputConfig`], [`AttachError::BudgetConfig`] or
/// [`AttachError::Host`].
pub fn attach(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
) -> Result<Attached, AttachError> {
    attach_inner(host, handle, cfg, None, None, AttachOptions::legacy())
}

/// `attach` with additive attach options.
///
/// `AttachOptions::frame_indexed_pcm_v1()` is an explicit opt-in. The host
/// accepts it only for a coherent L1 audio endpoint; incapable routes return
/// [`AttachError::Host`] without silently degrading to legacy mode.
///
/// **RT contract:** non-RT only.
///
/// # Errors
///
/// Same as [`attach`].
pub fn attach_with_options(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
    options: AttachOptions,
) -> Result<Attached, AttachError> {
    attach_inner(host, handle, cfg, None, None, options)
}

/// `attach` に scoped offline render attestation を明示入力する additive seam。
///
/// attestation がない既存の [`attach`] は常に `Unknown` のままである。
/// この seam は、attach 幾何条件が一致する positive attestationだけを
/// [`OfflineRenderSupport::Verified`] へ投影する。scope mismatch、
/// `NotRun`、`Unsupported`、`Failed` は `Unknown`、scope が一致する
/// `Declared` は `Declared` に留まり、いずれも `Verified` に昇格しない。
///
/// **RT contract:** non-RT only.
///
/// # Errors
///
/// [`attach`] と同じ [`AttachError`]。
pub fn attach_with_offline_attestation(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
    attestation: &OfflineRenderAttestation,
) -> Result<Attached, AttachError> {
    attach_inner(
        host,
        handle,
        cfg,
        Some(attestation.clone()),
        None,
        AttachOptions::legacy(),
    )
}

/// `attach_with_offline_attestation` with additive attach options.
///
/// The offline attestation projection remains scoped to the rf#1071 baseline.
/// Frame-indexed attach rejection cannot promote or mutate that baseline.
///
/// **RT contract:** non-RT only.
///
/// # Errors
///
/// Same as [`attach_with_offline_attestation`].
pub fn attach_with_offline_attestation_and_options(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
    attestation: &OfflineRenderAttestation,
    options: AttachOptions,
) -> Result<Attached, AttachError> {
    attach_inner(host, handle, cfg, Some(attestation.clone()), None, options)
}

/// `attach` with additive attach options and a scoped frame-indexed PCM
/// attestation.
///
/// The attestation is never promoted by declaration, contract identity,
/// `rf#1071` offline evidence, implementation availability, attach success,
/// or test-worker success. Only an exact plugin/instance/provenance/
/// evidence/geometry/budget scope in a
/// [`FrameIndexedPcmAttestationStatus::RuntimeVerified`] attestation makes
/// [`FrameIndexedPcmSurface::runtime_verified`] true. A mismatch leaves the
/// attach usable but non-positive and auditable.
///
/// **RT contract:** non-RT only.
///
/// # Errors
///
/// Same as [`attach`].
pub fn attach_with_frame_indexed_attestation_and_options(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
    attestation: &FrameIndexedPcmAttestation,
    options: AttachOptions,
) -> Result<Attached, AttachError> {
    attach_inner(host, handle, cfg, None, Some(attestation.clone()), options)
}

fn artifact_value(artifact: &OfflinePluginArtifact) -> &str {
    match artifact {
        OfflinePluginArtifact::BinarySha256(value)
        | OfflinePluginArtifact::FixtureVersion(value) => value,
    }
}

fn provenance_authority<T>(field: &ProvenanceField<T>) -> Option<ProvenanceAuthority> {
    match field {
        ProvenanceField::Value { authority, .. } => Some(*authority),
        _ => None,
    }
}

fn host_observed<T>(field: &ProvenanceField<T>) -> bool {
    provenance_authority(field) == Some(ProvenanceAuthority::HostObserved)
}

fn provenance_matches(
    scope: &OfflineRenderScope,
    expected_instance: Option<&str>,
    provenance: &PluginProvenance,
) -> bool {
    let descriptor_matches = provenance_authority(&provenance.descriptor)
        == Some(ProvenanceAuthority::ScanVerified)
        && provenance.descriptor.value().is_some_and(|descriptor| {
            descriptor.id == scope.plugin_id && descriptor.version == scope.plugin_version
        });
    let artifact_matches = host_observed(&provenance.artifact)
        && provenance.artifact.value().is_some_and(|artifact| {
            artifact_value(&scope.artifact) == artifact.value()
                && matches!(
                    (&scope.artifact, artifact),
                    (
                        OfflinePluginArtifact::BinarySha256(_),
                        PluginArtifactIdentity::BinarySha256(_)
                    ) | (
                        OfflinePluginArtifact::FixtureVersion(_),
                        PluginArtifactIdentity::FixtureVersion(_)
                    )
                )
        });
    let abi_matches = host_observed(&provenance.abi)
        && provenance.abi.value().is_some_and(|abi| {
            matches!(
                (scope.abi, abi.as_str()),
                (OfflinePluginAbi::Vst3, "vst3")
                    | (OfflinePluginAbi::Clap, "clap")
                    | (OfflinePluginAbi::RuviformNative, "ruviform-native")
            )
        });
    let host_mode_matches = host_observed(&provenance.host_mode)
        && provenance.host_mode.value().is_some_and(|mode| {
            matches!(
                (scope.host_mode, mode),
                (OfflineHostMode::L0, PluginHostMode::InProcess)
                    | (OfflineHostMode::L1, PluginHostMode::OutOfProcess)
            )
        });
    let revision_matches = host_observed(&provenance.adapter_revision)
        && provenance
            .adapter_revision
            .value()
            .is_some_and(|revision| *revision == scope.adapter_revision);
    let instance_matches = host_observed(&provenance.instance)
        && expected_instance.is_some_and(|expected| {
            provenance
                .instance
                .value()
                .is_some_and(|identity| identity.token == expected)
        });
    descriptor_matches
        && artifact_matches
        && abi_matches
        && host_mode_matches
        && revision_matches
        && instance_matches
}

fn query_provenance(host: &mut PluginHost, handle: PluginHandle) -> Option<Box<PluginProvenance>> {
    match host.execute(HostCommand::QueryProvenance { handle }) {
        Ok(HostReply::Provenance { provenance }) => Some(provenance),
        _ => None,
    }
}

fn transport_diagnostics_channel() -> (
    Producer<crate::TransportDiagnosticsRecord>,
    Consumer<crate::TransportDiagnosticsRecord>,
) {
    channel(REPORT_CHANNEL_CAPACITY)
}

fn validate_attach_buses(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
) -> Result<(), AttachError> {
    validate_buses(&cfg.buses, None).map_err(AttachError::Bus)?;
    // L1 reports `Unavailable` (no wire verb) — unverified, not
    // failed; the capability matrix records it and validation
    // continues on the declared table alone. Future `BusReport`
    // variants are likewise treated as unverified, never as failure.
    if let BusReport::Reported(reported) = host.buses(handle).map_err(AttachError::Host)? {
        validate_buses(&cfg.buses, Some(&reported)).map_err(AttachError::Bus)?;
    }
    let cfg_max = cfg.process_config.max_frames();
    let buses_fit = cfg
        .buses
        .iter()
        .all(|b| b.channels() <= cfg.bounds.channels);
    if cfg.bounds.max_frames < cfg_max || !buses_fit {
        return Err(AttachError::BoundsMismatch);
    }
    Ok(())
}

fn offline_support_for(
    attestation: Option<&OfflineRenderAttestation>,
    cfg: &AttachConfig,
    endpoint_latency: u32,
    provenance: Option<&PluginProvenance>,
) -> OfflineRenderSupport {
    attestation.map_or(OfflineRenderSupport::Unknown, |a| {
        a.support_for(
            cfg,
            endpoint_latency,
            provenance.is_some_and(|p| provenance_matches(a.scope(), a.instance_identity(), p)),
        )
    })
}

type InputParts = (
    Option<InputStage>,
    Option<Consumer<TimedMidiInput>>,
    Option<InputTx>,
);

fn input_parts(
    input: Option<InputConfig>,
    frame_base: TimeBase,
) -> Result<InputParts, AttachError> {
    match input {
        Some(config) => {
            if config.channel_capacity == 0 || config.channel_capacity > INPUT_STAGE_CAPACITY {
                return Err(AttachError::InputConfig);
            }
            let (tx, rx) = channel::<TimedMidiInput>(config.channel_capacity);
            Ok((
                Some(InputStage::new(frame_base)),
                Some(rx),
                Some(InputTx::new(tx)),
            ))
        }
        None => Ok((None, None, None)),
    }
}

fn attach_inner(
    host: &mut PluginHost,
    handle: PluginHandle,
    cfg: &AttachConfig,
    attestation: Option<OfflineRenderAttestation>,
    frame_indexed_attestation: Option<FrameIndexedPcmAttestation>,
    options: AttachOptions,
) -> Result<Attached, AttachError> {
    if cfg.budget.max_events_per_span > MAX_NODE_EVENTS_PER_SPAN {
        return Err(AttachError::BudgetConfig);
    }
    validate_attach_buses(host, handle, cfg)?;
    let ports: Vec<PortDef> = cfg
        .buses
        .iter()
        .map(|b| bus_to_port_def(b, cfg.port_format))
        .collect();
    let endpoint = host
        .prepare_endpoint_with_options(handle, cfg.bounds, options.endpoint_options())
        .map_err(AttachError::Host)?;
    // Query provenance only after endpoint validation/attach rejection ordering.
    // `QueryProvenance` can drain an L1 endpoint channel; running it before the
    // host preflight would make even a rejected attestation attach mutate
    // per-attach bookkeeping. Keeping the query here preserves the host's
    // pre-mutation rejection boundary without changing drain-on-execute L1
    // semantics.
    let provenance = (attestation.is_some() || frame_indexed_attestation.is_some())
        .then(|| query_provenance(host, handle))
        .flatten();
    let endpoint_detach_token = endpoint.detach_token();
    let frame_ring_identity = endpoint.frame_ring_endpoint_identity();
    let frame_ring_diagnostics_control = endpoint
        .frame_ring_diagnostics_control()
        .unwrap_or_default();
    let endpoint_latency = endpoint.latency_frames();
    let frame_indexed_pcm = FrameIndexedPcmSurface::new(
        &endpoint,
        cfg,
        frame_indexed_attestation,
        provenance.as_deref(),
    );
    let offline_support = offline_support_for(
        attestation.as_ref(),
        cfg,
        endpoint_latency,
        provenance.as_deref(),
    );
    let contract =
        contract_from_process_config(&cfg.process_config, InBlockTransportSupport::Unknown);
    let (ctrl_tx, ctrl_rx) = channel::<NodeControl>(CONTROL_CHANNEL_CAPACITY);
    let (report_tx, report_rx) = channel::<NodeReport>(REPORT_CHANNEL_CAPACITY);
    let (outcome_report_tx, outcome_report_rx) =
        channel::<ProcessOutcomeReport>(REPORT_CHANNEL_CAPACITY);
    let (diag_tx, diag_rx) = transport_diagnostics_channel();
    let (frame_ring_diag_tx, frame_ring_diag_rx) =
        channel::<FrameRingDiagnosticsRecord>(FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY);
    let status = Arc::new(NodeStatus::default());
    let epoch = ruviform_media_core::ClockEpochId::new(0);
    let (input_stage, input_rx, input_tx) = input_parts(cfg.input, cfg.frame_base)?;
    // Plan-retirement channels: the node vaults hold the `Producer`
    // halves (RT side); `PluginNodeControl` holds the `Consumer`
    // halves and drains them on `drain_reports`, so evicted and
    // reject-path plan `Arc`s are freed off the RT thread.
    let (plan_retire_tx, plan_retire_rx) =
        channel::<Arc<TransportPlan<EventKind>>>(PLAN_RETIRE_CAPACITY);
    let (chunk_retire_tx, chunk_retire_rx) =
        channel::<Arc<ControlChunkPlan>>(CHUNK_PLAN_RETIRE_CAPACITY);
    let node = PluginNode::new(
        endpoint,
        &cfg.buses,
        contract,
        cfg.policy,
        cfg.budget,
        cfg.frame_base,
        epoch,
        ctrl_rx,
        report_tx,
        outcome_report_tx,
        diag_tx,
        frame_ring_diag_tx,
        frame_ring_identity,
        plan_retire_tx,
        chunk_retire_tx,
        Arc::clone(&status),
        cfg.bounds.max_frames as usize,
        input_stage,
        input_rx,
        attestation,
        offline_support,
    );
    // Single origin: `cfg.frame_base` feeds both halves, so
    // `control.frame_base()` and `node.frame_base()` can never diverge.
    let diagnostics =
        PluginNodeDiagnostics::new(diag_rx, frame_ring_diag_rx, frame_ring_diagnostics_control);
    let control = PluginNodeControl::new(
        ctrl_tx,
        report_rx,
        outcome_report_rx,
        diagnostics,
        plan_retire_rx,
        chunk_retire_rx,
        status,
        cfg.frame_base,
        contract.max_frames,
        endpoint_detach_token,
    );
    Ok(Attached {
        node,
        control,
        ports,
        input_tx,
        frame_indexed_pcm,
    })
}
