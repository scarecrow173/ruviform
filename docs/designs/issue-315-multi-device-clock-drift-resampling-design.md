---
id: "DESIGN-035cMV2pCFRIvSvxuNw0yG"
type: "design"
status: "draft"
lifecycle: "draft"
title: "Issue #315 Multi-device Audio Clock / Drift・Resampling Generic Capability — product-neutral contract design"
created: "2026-12-11"
updated: "2026-12-12"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/315"
    - "https://github.com/scarecrow173/synvelis/issues/119"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  realizes: []
  supersedes: []
---

# Issue #315 Multi-device Audio Clock / Drift・Resampling Generic Capability — product-neutral 契約設計

## Context

Issue #187/#251 が確立した同一 Clock Domain の Input/Duplex 契約（`ClockDomainId`・`same_clock_domain`・`InputStamp`/`ClockAnchor`/`map_stamp_to_frame`・`StreamLatency`・`DeviceError::ClockDiscontinuity`）は、**異なる Clock Domain を持つ複数 Device 間の Drift 補正・Resample を保証しない**。Issue #315 は Synvelis RCD-F01（synvelis#119）の将来需要に対し、この Generic Capability を Ruviform が所有することを定める。

旧 POLICIES の「Consumer 需要待ち Deferred」記述は 2026-12-11 施行の新 POLICIES.md で廃止され、起票済み Issue は Consumer を待たず進める。**追記（2026-12-11 Issue 改訂）**: Issue #315 本文は同日改訂され、旧 Acceptance の **Activation Gate**（実 2-Device drift scenario・要求 OS/Backend・Latency/精度/CPU/Memory 予算・#251 Gap の測定と決裁）は廃止された。改訂後は設計のみでなく PoC・予算策定・ADR・実装・検証を Issue 内で進める。本書は当初の契約設計 Slice を記録したものであり、採用 Backend・PLL/Resampler アルゴリズム・最大 Drift・Time Domain/FP 精度・Latency Budget の「未決・要実測」は Deferred Design Concerns に列挙したままだが、一部は後続 Slice の計測で決定可能になった（末尾「Slice 1 PoC/計測追補」参照）。

再利用する既存語彙（新規 Clock 正本は作らない）:

- `ruviform-media-core::timed_input`: `ClockDomainId`（`UNKNOWN`/`SAMPLE_CLOCK`/`MONOTONIC`+backend 採番）、`InputStamp`、`ClockAnchor`、`map_stamp_to_frame`、`MapRejection`、`weaker_provenance`
- `ruviform-media-core::observe`: `TimestampProvenance`（`Carried`>`Derived`>`Estimated`）、`MediaTimestamp`、`TickTimestamp`、`observe_timing`→`TimingObservation`（`drift_ppm`/`discontinuities`/`drop_candidates`、非 RT 観測 primitive）
- `ruviform-media-core::transport_schedule`: `ClockEpochId`、`EngineFrame`（`same_epoch`/`checked_offset`/`advance`）
- `ruviform-media-core::time`: `MediaTime`/`MediaDuration`/`TimeBase`/`Rounding`（有理数時刻変換）
- `ruviform-audio-core::device`: `same_clock_domain`（equal かつ非 `UNKNOWN` のみ真）、`InputStream`/`OutputStream`、`InputCallbackInfo{timestamp, clock_domain, frame_position}`、`InputTimestamp{callback, capture}`、`OutputTimestamp{callback, playback}`、`StreamLatency{frames, coverage, provenance}`、`LatencyCoverage`、`DeviceError::ClockDiscontinuity`、`DEVICE_CLOCK_TIMEBASE`（ns）
- `ruviform-media-io::frame`: `NativeAudioFrame`（f64 native scale・`transforms: Vec<PcmTransform>`・`pts: TickTimestamp`）、`PcmTransform`（`IntegerWidenedToF64`/`Float32WidenedToF64`/`Normalized`/`Quantized`/`Resampled`）と `is_lossy()`
- `ruviform-dsp::resample::LinearResampler`（f64 step・RT-suitable state update）、`ruviform-numeric::resample::ResamplePlan`/`ResampleParams::stable_id`（polyphase Blackman-sinc FIR・offline 品質）
- `ruviform-audio-test`: `VirtualClock`/`VirtualClockConfig{drift_ppm}`（deterministic drift scenario、#628 Closed）
- `ruviform-audio::typed::probe::time`: `Alignment::{Aligned, Conditional, Incomparable{reason}}`・`IncomparableReason`・`AlignPolicy`・`LatencyKnowledge`（#309 観測整列契約・実装済み）

## Scope

### In Scope

- 複数 Input/Output Device の ClockDomain/Epoch/Rate/Timestamp Quality 間関係を記述する product-neutral な契約語彙（`ClockRelation`・rate/drift model・evidence・error budget）
- Raw Native PCM の不変保持と Derived Stream+Provenance の境界（変換鎖・loss 分類・relation snapshot）
- Capabilities / ResourceBudget / FailStop / DegradedWithExplicitConsent の generic な品質交渉契約
- Explicit Resampler/Timebase Mapping の要求形（誰が・何を・どの予算で変換するか）
- RT noalloc/no blocking・bounded buffer・discontinuity 通知の契約
- 契約型の骨格（型シグネチャ・variant・doc 契約）の設計文書内定義。crate への実装は次 Slice

### Out of Scope

- 実装コード（型の crate 配置・関数実装・テスト）。本書は契約設計のみ
- ~~採用 Backend の決定、PLL/drift 推定アルゴリズム、Resampler アルゴリズム選択、最大 Drift、Time Domain/FP 精度、Latency Budget の数値~~ → **2026-12-11 改訂で本 Issue の範囲に取り込まれた**。Slice 1 PoC の計測結果と決定は `docs/adr/issue-315-clock-sync-estimator-resampler-backend-budgets.md`（proposed）に記録
- ~~Activation Gate の充足~~ → **2026-12-11 Issue 改訂で廃止**（旧 Acceptance 要件。実 2-Device scenario・#251 Gap 測定は改訂後本文の詳細項目として残る）
- Synvelis の Take/Comp/Placement/UX 意味論 — crate に持ち込まない
- 既存同 Clock 契約（#187/#251/#309）の変更 — additive のみ・非破壊

## Design Decisions

### D1. 契約の配置と依存方向

新規 crate は作らない。既存 DAG の境界に沿って 3 層に分ける:

| 層 | crate | 責務 |
| --- | --- | --- |
| 時刻語彙 | `ruviform-media-core`（`timed_input` 隣の新 module。名称は実装 slice で確定） | `ClockRelation`/`ClockRateModel`/`ClockEvidence`/`ClockIncomparableReason`/`SyncResourceBudget`/`DegradationConsent` 等の `Copy` 値型と、整数厳密な純粋関数のみ。device 非依存 |
| device 境界 | `ruviform-audio-core::device` | stream が報告する `ClockSyncCapability` 照会（additive・default は正直な unsupported/unknown）、`ClockSyncRequest` の受理形 |
| 実行 | consumer/engine + `ruviform-dsp`/`ruviform-numeric`/`ruviform-audio-test` | drift 推定（非 RT）、resample plan 生成、`VirtualClock` による deterministic scenario |

依存方向は `media-core` ← `audio-core` ← consumer のまま。`ruviform-dsp` は media-core 依存、`ruviform-numeric` は std のみの primitives 層（依存なし）を維持し、device 層は resampler 実装を知らない（plan/params の provenance 文字列のみ運ぶ）。drift 推定アルゴリズムは media-core に置かない — 観測 primitive（`observe_timing`）は再利用するが、model 構築は非 RT の consumer/engine 責務。

### D2. `ClockRelation` — domain 間関係の 3 値 + evidence

Issue 指定の `ClockRelation{Aligned/Estimated/Incomparable, evidence}` を核とする。配置は media-core・`#[non_exhaustive]`・`Copy` を目指す（`ClockEvidence` が `Copy` でない設計になった場合は `Clone` に落とす — 骨格段階の判断は実装 slice）:

```rust
#[non_exhaustive]
pub enum ClockRelation {
    /// 2 つの clock domain が同一（`same_clock_domain` 規則: equal かつ非 UNKNOWN）。
    /// stamp は anchor 経由なしに直接比較可能。drift model 不要。
    Aligned { domain: ClockDomainId },
    /// 異 domain だが率・offset・drift の model と誤差上限が evidence 付きで存在。
    /// 比較は model 経由のみ。誤差は error_budget に明示される。
    Estimated {
        /// source domain → target domain の変換 model。
        model: ClockRateModel,
        /// model の worst-case 誤差（target tick 単位・validity window 内）。
        error_budget: u64,
        /// relation を支える証拠（D3）。
        evidence: ClockEvidence,
        /// relation 全体の provenance — evidence 各々の弱い方
        /// （`weaker_provenance` で畳み込む）。
        provenance: TimestampProvenance,
    },
    /// 正直な関係を述べられない — reason は型で列挙。
    Incomparable { reason: ClockIncomparableReason },
}
```

`ClockIncomparableReason`（`#[non_exhaustive]`、#309 `IncomparableReason` と同型の失敗を型で表す方針）:

- `UnknownDomain` — いずれかの domain が `ClockDomainId::UNKNOWN`（同一性を証明不能）
- `NoEvidence` — rate/drift model を支える evidence がない
- `EpochMismatch` — anchor epoch が異なる（device restart・stream 再構成で座標が無効化）
- `MeasurementExpired` — model の validity window 外（再測定が必要）
- `UnsupportedRate` — consumer policy が rate 変換を許可しない（#309 `AlignPolicy::allow_rate_conversion` と同規則）
- `TimestampUnavailable` — drift 推定に必要な timestamp/frame_position が backend 未報告

`ClockEvidence`（`#[non_exhaustive]`）— relation の根拠を列挙し、各 variant が provenance を含意する:

| variant | 意味 | 含意する provenance 上限 |
| --- | --- | --- |
| `SameDomain` | 両 stream が同一非 `UNKNOWN` domain id を報告 | `Carried`（同一性は backend 報告の事実） |
| `AnchorCorrespondence` | 両 domain の `ClockAnchor` が共通 engine frame を指す測定済み対応 | anchor.calibration に従う |
| `BackendDeclaration` | backend が cross-device 同期を宣言（測定なし） | `Derived` 上限 — 測定済みと偽らない |
| `Measurement` | `observe_timing` 等による timestamp 列の実測窓 | 観測方法が正当化する範囲（`Carried`〜`Estimated`） |

`Aligned` は「検証済みの整列」ではなく **domain の同一性**を表す — `same_clock_domain` と同じ正直さの規則（`UNKNOWN` 同士は `Aligned` を名乗れない）。異 domain で物理的に同期していても、model+evidence がなければ `Incomparable` であり、`Estimated` は必ず誤差上限を伴う。

### D3. `ClockRateModel` / drift・jump の表現

`Estimated` が運ぶ率関係 model。骨格:

```rust
#[non_exhaustive]
pub enum ClockRateModel {
    /// 宣言 rate の有理数変換のみ（48k↔44.1k 等）。drift 補正を主張しない。
    /// provenance は `Derived` 上限。
    DeclaredRatio { source: TimeBase, target: TimeBase },
    /// 測定済み affine+drift model。offset・率比・ppm drift・有効窓を持つ。
    /// validity window 外は `Incomparable{MeasurementExpired}`。
    Tracked {
        offset_ticks: i128,
        ratio_num: u64,
        ratio_den: u64,
        /// ppm 単位の drift 係数（符号付き有理数）。単位・精度の
        /// 最終決定は未決・要実測（Deferred 参照）。
        drift_ppm_num: i64,
        drift_ppm_den: u64,
        /// model が有効な source tick 範囲 [from, until)。
        valid_from: u64,
        valid_until: u64,
    },
}
```

規則:

- **drift は観測であって仮定ではない**: `Tracked` は `observe_timing`→`TimingObservation`（`drift_ppm`/`discontinuities`）等の非 RT 観測から構築し、構築根拠は `ClockEvidence::Measurement` に記録する。未測定 drift を `Tracked` として発行しない。
- **jump/discontinuity で model を跨がない**: `DeviceError::ClockDiscontinuity` 通知・`MapRejection::EpochMismatch` と同規則で、断絶の前後を同一 model/anchor で join しない。断絶後は再測定 → 新 `ClockRelation`、または `Incomparable` へ退避。
- **変換の唯一権威を維持**: domain 間の時刻写像は `ClockAnchor`+`map_stamp_to_frame`（stamp→engine frame）と本 model（engine frame→他 domain）の合成で行い、model が anchor を bypass しない。anchor は非 RT で calibrate され、RT は読むだけ。
- **時刻変換は有理数厳密**: rate 変換は `MediaDuration::convert`/`TimeBase` の有理数経路を使い、`f64` seconds を中間表現にしない（`MasterClock`/`DEVICE_CLOCK_TIMEBASE` と同規則）。

### D4. Raw Native 保存 vs Derived Stream+Provenance の境界

- **Raw/Native stream**: device callback の PCM は出所・Format・Frame Timestamp を不変保持する。`source`（device/stream 識別）、`AudioFormat`（rate/layout/`SampleFormat` — `F32`/`F64`/整数全種が型として存在）、frame 0 の `InputStamp`/`frame_position`、変換履歴は空または非損失 widening のみ（`PcmTransform::IntegerWidenedToF64`/`Float32WidenedToF64` は `is_lossy()=false`）。`NativeAudioFrame` がこの語彙を既に体現しており、device 層 PCM も同原則: **callback 内で暗黙の丸め・resample・format 変換を行わない**。
- **Derived Stream**: 明示 transform の結果として新しい stream identity を持ち、provenance を運ぶ。骨格:

```rust
pub struct DerivedStreamProvenance {
    /// 入力となった native stream 参照（1 つ以上・順序付き）。
    pub sources: Vec<StreamRef>,
    /// 適用した変換鎖（順序付き・各段が loss 分類を持つ）。
    pub transforms: Vec<DerivedTransform>,
    /// 変換に使った ClockRelation の snapshot（Estimated なら
    /// error_budget/provenance を含む）。Aligned 変換は domain
    /// identity のみ記録。
    pub clock_relation: ClockRelation,
    /// 変換全体の worst-case 誤差（frame 単位・target rate 基準）。
    pub error_budget: u64,
    /// 鎖全体の provenance — 最も弱い段に従う。
    pub provenance: TimestampProvenance,
}
```

`DerivedTransform`（`#[non_exhaustive]`）: `RateConvert { params_id, direction }`（`ResampleParams::stable_id` 相当の決定的 ID を provenance として運ぶ）、`TimebaseMap { from, to, rounding }`、`FormatConvert { from, to }`（`PcmTransform` と同じ loss 分類規則: `Resampled`/`Normalized`/`Quantized` は lossy）。

規則:

- **無断 Resample 禁止**: rate 変換は consumer が明示要求した Derived Stream のみ。device/backend/adapter 層は native PCM を変換しない。
- **f32-only 前提禁止**: native PCM は native 精度（`SampleFormat` 全種 + `NativeAudioFrame` の f64 scale 経路）を保持する。`f32` は consumer が選ぶ明示的な `FormatConvert` 段としてのみ現れる — AudioLens f64 fidelity を守る。
- **位相同期保証なし**: 本契約が整列するのは timestamp/clock domain のみ。波形位相・サンプル単位の位相合わせは保証せず、consumer が必要なら別途明示 transform として要求する。
- **loss は見える**: Derived Stream の `is_lossy()` は変換鎖の畳み込みで、`PcmTransform::is_lossy()` と同じく lossy 段を隠さない。

### D5. Capabilities / ResourceBudget / FailStop / DegradedWithExplicitConsent

```rust
/// stream/device が非 RT 照会で報告する同期 capability。
/// 「報告不能」は Option/enum で型表現し、Ok(0) や捏造値で埋めない。
pub struct ClockSyncCapability {
    /// clock domain を識別できるか（`clock_domain() != UNKNOWN`）。
    pub domain_identification: CapabilityState,
    /// capture/playback timestamp を報告するか（`InputTimestamp::capture`/
    /// `OutputTimestamp::playback`/`frame_position` の報告可否）。
    pub timestamp_reporting: CapabilityState,
    /// drift 推定に十分な timestamp 密度・連続性があるか
    /// （`observe_timing` が意味ある `TimingObservation` を返せるか）。
    pub drift_observability: CapabilityState,
    /// backend が cross-device clock 関係を宣言できるか
    /// （`ClockEvidence::BackendDeclaration` を出せるか）。
    pub cross_clock_evidence: CapabilityState,
}

#[non_exhaustive]
pub enum CapabilityState { Supported, Unsupported, Unknown }
```

```rust
/// consumer が宣言する同期予算 — 全て frames/ppm/tick の整数単位。
pub struct SyncResourceBudget {
    /// 許容する最大 drift（ppm）。超過は FailStop または consent 要。
    pub max_drift_ppm: u32,
    /// 追加 latency 上限（target stream rate の frame 単位）。
    pub max_latency_frames: u64,
    /// drift jitter 吸収 buffer の上限（frame 単位・bounded）。
    pub max_buffer_frames: u64,
    /// alignment/resample の誤差上限（#309 `AlignPolicy::max_error_frames` と同概念）。
    pub max_error_frames: u64,
}

/// degraded 動作で許容する品質低下の列挙。
#[non_exhaustive]
pub enum DegradationKind {
    /// ClockRelation が要求未満（Estimated で誤差上限超過を含む）。
    RelationDowngrade,
    /// latency が budget 超過（bounded buffer で吸収・超過分は drop 計数）。
    LatencyBoundExceeded,
    /// coverage gap（timestamp 欠落区間の未整列配送）。
    CoverageGap,
}

/// 明示 consent — degraded 継続に必要な consumer の宣言。
/// consent は DerivedStreamProvenance/診断記録に残り、silent degrade はない。
pub struct DegradationConsent {
    /// 許容する低下種別。
    pub allowed: Vec<DegradationKind>, // 骨格: Vec で表現・実装で bitset/enum set に最適化可
    /// 許容する error budget 上限（frames）。
    pub max_error_frames: u64,
}

/// consumer の同期要求。
pub struct ClockSyncRequest {
    /// 要求する最低 relation 品質（Aligned > Estimated{error≤budget} > Incomparable 不可）。
    pub required_relation: RelationFloor,
    /// 宣言予算。
    pub budget: SyncResourceBudget,
    /// 要件未達時のポリシー。
    pub on_degrade: SyncDegradationPolicy,
}

#[non_exhaustive]
pub enum RelationFloor {
    /// 同一 domain のみ受理。
    AlignedOnly,
    /// Estimated{error_budget ≤ max_error_frames} まで受理。
    EstimatedWithin { max_error_frames: u64 },
    /// Incomparable も native-only 配送として受理（変換なし・整列なしの明示）。
    NativeOnly,
}

#[non_exhaustive]
pub enum SyncDegradationPolicy {
    /// 要件未達は FailStop — typed error で停止。native PCM の黙った整列はしない。
    FailStop,
    /// consent 済みの低下のみ許容して継続。degradation は provenance に記録。
    DegradeWithExplicitConsent(DegradationConsent),
}
```

規則:

- **FailStop が既定**: `ClockSyncRequest` を出さない consumer は device の native stream をそのまま受け取り、clock 間の関係を主張しない。`Estimated` への降格・`Incomparable` での継続は全て `DegradeWithExplicitConsent` の明示が必要。
- **consent は記録される**: degraded で生成された Derived Stream は `DerivedStreamProvenance.clock_relation`/`error_budget`/`provenance` に低下内容を刻み、consumer は後から「どの品質で得たか」を照会できる。
- **capability は正直**: backend が報告できない項目は `Unsupported`/`Unknown` であり、`Ok(0)`・推定値で埋めない（#187 `input_latency`/`LatencyCoverage::Unknown` と同規則）。

### D6. RT 契約

- 新規値型は全て `Copy`/POD を目指し、公開 enum は `#[non_exhaustive]`。API 単位に `**RT contract:**` doc ラベルを付与（既存規約踏襲）。
- **RT path が運ぶもの**: stamp（`InputStamp`/`MediaTimestamp`）・`frame_position`・precomputed resampler state（`LinearResampler` は state update only で RT-suitable と明記済み）・bounded buffer への参照のみ。
- **非 RT に限定するもの**: `ClockRelation`/`ClockRateModel` の構築・更新（drift 推定・window 管理）、`ClockSyncCapability`/`ClockSyncRequest`/consent の解釈、`DerivedStreamProvenance` の組立、resample plan 生成（`ResamplePlan`/係数計算）。
- **discontinuity**: jump/restart/overload は `DeviceError::ClockDiscontinuity`（既存）で通知。RT callback は block/panic せず、model/anchor の無効化は非 RT が処理する。drift jitter 吸収 buffer は `SyncResourceBudget::max_buffer_frames` で有界、溢れは drop 計数（`observe_timing` の `drop_candidates` と同じく隠さない）。
- **RT noalloc/no blocking**: callback 内での relation 計算・alloc・I/O・無制限待機は禁止（realtime ADR と同規則）。

### D7. 既存契約との関係（非破壊）

- **#187 同 Clock 契約は不変**: `Aligned` は `same_clock_domain` の結果を包むだけで、`clock_domain()`/`InputStamp`/`ClockAnchor`/`map_stamp_to_frame`/`StreamLatency`/`DeviceError::ClockDiscontinuity` を変更しない。duplex の同一 clock 判定は従来通り `same_clock_domain` を使う。
- **#309 `Alignment` との対応（置き換えない）**: `ClockRelation` は stream/domain 級の粗い関係、#309 `Alignment` は probe 観測 span 級の整列。写像規則: `Aligned`→`Aligned`、`Estimated`→`Conditional`（conditions に error_budget/provenance を写す）、`Incomparable`→`Incomparable`（reason を対応付け）。consumer が `ObservationSpan` を構築する際に変換し、`ClockRelation` は `ruviform-audio`（probe 層）に依存しない — media-core に留める。
- **`map_stamp_to_frame` は唯一権威のまま**: `Estimated` relation は「両 domain の anchor 経由 + rate model」の合成であり、stamp→frame 変換を bypass しない。
- **`TimestampProvenance`/`MediaTimestamp`/`TickTimestamp`/`LatencyKnowledge`/`PcmTransform`/`NativeAudioFrame`/`observe_timing`/`TimingObservation`/`ResampleParams::stable_id` を再利用**。新語彙は relation/model/evidence/budget/consent/provenance-snapshot のみ。
- **`MasterClock`（ruviform-rt）は不変**: A/V sync 参照のまま。本契約は device clock 間関係であり、MasterClock の publish/tick 契約を変更しない。
- **#251 実 backend・#628/#629 test runtime は無変更**: capability 照会は additive で default は正直な `Unsupported`/`Unknown`。`VirtualClock{drift_ppm}` は deterministic scenario の既存足場として利用。

### D8. 不変条件（honesty rules）

1. `UNKNOWN` domain は `Aligned` を名乗れない（`same_clock_domain` 規則の継承）。
2. **未測定の drift を補正しない** — `Tracked` model は必ず `ClockEvidence::Measurement`（またはそれに準ずる実測根拠）と `error_budget` を持つ。`DeclaredRatio` のみでは drift 補正を主張しない（provenance=`Derived` 上限）。
3. native PCM の暗黙変換禁止 — f32-only 前提なし・無断 resample なし・位相同期保証なし。
4. degradation は必ず consent 記録付き — silent degrade なし。`FailStop` が既定。
5. Synvelis の Take/Comp/Placement/UX を crate に持ち込まない — 本契約は device clock の generic 品質のみ。
6. jump/discontinuity で model/anchor を跨いで join しない（`EpochMismatch`/`ClockDiscontinuity` 規則）。
7. 「未計測 drift の補正成功」を主張しない — 契約設計 slice では実測を主張しなかった。drift 補正の実測・実証は改訂後 Issue の PoC/実装 slice で行い、結果は ADR（`docs/adr/issue-315-clock-sync-estimator-resampler-backend-budgets.md`、proposed）に記録する。

## Data Flow

- **非 RT（capability/要求）**: consumer が `InputStream`/`OutputStream` の `ClockSyncCapability` を照会 → `ClockSyncRequest{required_relation, budget, on_degrade}` を宣言 → relation estimator（非 RT・測定駆動）が `ClockRelation` を mint（`Aligned`/`Estimated{model,error_budget,evidence}`/`Incomparable{reason}`）→ budget/consent 検査 → `DegradeWithExplicitConsent` なら低下を provenance に記録して継続、`FailStop` なら typed error で停止。
- **非 RT（Derived 構成）**: native stream → 明示 `DerivedTransform` 鎖（`RateConvert`/`TimebaseMap`/`FormatConvert`）→ `DerivedStreamProvenance{sources, transforms, clock_relation, error_budget, provenance}` を付与して Derived Stream を生成。resample plan（`ResampleParams`/`stable_id`）はここで確定。
- **RT**: native PCM + stamps/positions → bounded handoff（SPSC・pool）→ 非 RT で Derived 変換適用 or native 保存。RT callback は resampler state 更新と bounded copy のみ。
- **drift 観測**: timestamp 列（`frame_position`/`InputStamp`/`capture`）→ `observe_timing` → `TimingObservation{drift_ppm, discontinuities, drop_candidates}` → relation estimator が `Tracked` model を更新（validity window 内のみ有効）→ window 超過・discontinuity で `MeasurementExpired`/`EpochMismatch` → 再測定 or `Incomparable`。

## Non-Functional Constraints

- additive のみ（既存 trait への追加は default method・既存型の変更なし）。`unsafe` 不使用。公開 enum は `#[non_exhaustive]`。`**RT contract:**` doc ラベルを API 単位で付与。
- cpal/OS 型・エラー・feature を公開 API に露出しない。`ruviform-rt` は audio-device の dev-dep のみの既存境界を維持。
- 全ての「報告不能」「未測定」「未対応」は `Option`/`Unsupported`/`Unknown`/`Incomparable{reason}` で型表現し、`Ok(0)`・推定値・黙った補完で埋めない。
- 文書のみの変更 — `mise run fmt-check`（prek file hygiene: trailing whitespace・EOF・mixed line endings・YAML/TOML）を Pass させる。Rust test は対象外（POLICIES §5: 文書のみの変更は軽量チェックのみ）。

## Risks and Trade-offs

- **契約が実測なしに複雑化するリスク**: 骨格型のみを定義し、実測依存項目は全て Deferred 表に「未決・要実測」として隔離。実装 slice で測定結果を見てからアルゴリズム・数値を決める。
- **`Estimated` の誤用（consumer が error_budget/provenance を無視）**: `ClockRelation::Estimated` は `error_budget`/`evidence`/`provenance` を型で保持し、Derived Stream provenance に刻む。consumer が無視しても provenance は失われない。
- **#309 `Alignment` との語彙重複・混同**: 層の違い（stream/domain vs probe 観測 span）と写像規則を D7 に明記。`ClockRelation` は media-core に留め、`ruviform-audio` probe 層への依存を作らない。
- **`ClockRateModel::Tracked` の精度未決**: offset/ratio/drift の単位と FP 精度は未決・要実測。骨格では `i128`/`u64`/ppm 有理数で表現し、最終形は実測後の ADR で決める。
- **capability が常に `Unsupported`/`Unknown` に留まるリスク**: backend が cross-device clock evidence を報告できない場合、`Estimated` は `BackendDeclaration`/`Measurement` のみに依存し、`Incomparable` が正直な答えになる。これは仕様であり欠陥ではない。

## Deferred Design Concerns

| 論点 | 本設計での扱い | 移管先 / 解除条件 | リスク |
| --- | --- | --- | --- |
| 採用 Backend（cross-device clock evidence を報告できる backend） | **未決・要実測** — capability は型で表現・実装済み（`clock_sync_capability()`）だが、どの backend が `domain_identification`/`timestamp_reporting`/`drift_observability`/`cross_clock_evidence` を実際に報告できるかは未計測 | 実 2-Device scenario（改訂後 Issue 詳細）で OS/Backend を測定・決裁 | capability が常に `Unsupported`/`Unknown` に留まり `Incomparable` が既定になる |
| PLL/drift 推定アルゴリズム | **Slice 1-3 で計測済み → ADR D1 で決定（proposed）** — Batch LSQ（offline 較正・jitter 耐性実証済み）採用、Online weighted LSQ（λ=1.0= batch 等価 O(1)-state 参照 / λ<1= 指数 forgetting）が jitter 耐性 streaming の第一候補（この計測 sweep では windowed の aliasing による壊滅的破綻は観測されなかったが最適 λ は scenario 依存・単調収束ではない、catalog jitter で正符号 ~0.5-1 s・~1 ppm 級 ~4-5 s が観測 span の目安）。Windowed LSQ は clean/低 jitter の副次候補、Endpoint/固定 gain AlphaBeta は計測で棄却 | ADR 批准 + λ 選択規則・推定器の製品化判断（media-core 昇格・λ 既定値/適応規則・validity 意味論）+ 実 backend jitter での再評価 | model が実 drift を捉えられず `error_budget` が過大または無効 |
| Resampler アルゴリズム選択 | **Slice 1 で計測済み → ADR D2 で決定（proposed）** — 静的有理比は f64 `ResamplePlan`（−116 dBFS）採用・`LinearResampler`（f32, −31 dBFS）は derived path から除外。drift 時変動比は現行候補で不可能と確定 → 次 Slice で variable-step/2 段構成を設計 | drift resampler 設計 Slice | RT budget 超過または品質不足 |
| 最大 Drift（ppm）対応範囲 | **Slice 1 で計測済み → ADR D6 で 2000 ppm を提案（proposed）** — LSQ/Windowed は ±2000 ppm を clean で <0.75 ppm で捕捉。超過は `Incomparable`/degrade | 実 2-Device scenario での再評価 | range 外で `FailStop` 多発または `Incomparable` 既定 |
| Time Domain / FP 精度 | **Slice 1 で決定（ADR D3/D4、proposed）** — 参照グリッド上 engine frame 権威・`ClockRateModel` 厳密有理数・f64 は非 RT 計測と f64 resampler のみ | ADR 批准 | 精度不足または過剰設計（f64 依存の混入）— 契約型は既に厳密有理数で実装済み |
| Latency/Buffer Budget 数値 | **未確定・要実測** — Slice 3 で推定器側の観測要件は計測済み（catalog jitter で正符号 ~0.5-1 s・~1 ppm 級 ~4-5 s、単一の必要 span 数は存在しない）だが、実 backend の timestamp 分解能・delivery ジッタ・真の latency は未計測 | 実 2-Device scenario | jitter 吸収不足で `CoverageGap`/`drop_candidates` 多発 |
| ~~Activation Gate~~ | **2026-12-11 Issue 改訂で廃止** — 旧 Acceptance 要件。実 2-Device scenario・#251 Gap 測定は改訂後本文の詳細項目として残る | — | — |
| module 配置の最終確定 | **Slice 1-3 で実装済み** — `media-core::clock_sync`、`media-io::derived`、`audio-core` `clock_sync_capability()`、`audio-test::clock_sync`/`clock_fit`（`OnlineLeastSquares` 含む）/`clock_intervals` | 命名変更が必要になった場合のみ | 低リスク |

## Verification Notes

- [ ] `mise run fmt-check` Pass（`cargo fmt --all -- --check` + prek file hygiene: trailing whitespace・EOF・mixed line endings・YAML/TOML）
- [ ] 既存同 Clock 契約（#187 `timed_input`/`device`・#251 実 backend・#309 `Alignment`）の型・doc を変更していない（additive 設計のみ・非破壊）
- [ ] 未決・要実測項目が Deferred Design Concerns に全て列挙され、未計測 drift の補正成功を主張していない
- [ ] `docs/designs/README.md` index に本書の行が追加されている（既存慣行どおり active tier 末尾へ 1 行追加。全量 `index apply` の再生成は本 slice の対象外）
- [ ] Issue #315 コメントで「2026-11-13 Stage 1 — Deferred」記述と新 POLICIES.md の整合（設計 Slice は着手可能・実測 Activation Gate は別途残る）を記録

## Slice 1 PoC/計測追補（2026-12-11）

改訂後 Issue #315 の最初の詳細塊に対応する Slice で、契約骨格の実装と決定的 scenario・PoC 計測を行った。決定の記録は ADR `docs/adr/issue-315-clock-sync-estimator-resampler-backend-budgets.md`（status: proposed）に集約する。

### 実装した契約骨格（additive）

- `ruviform-media-core::clock_sync`: `ClockRelation{Aligned/Estimated/Incomparable}` + `ClockEvidence`、`ClockRateModel{DeclaredRatio/Tracked}`（`map_ticks` は厳密有理数・ties-to-even）、`ClockSyncCapability`/`unreported_for_domain`、`SyncResourceBudget`、`SyncDegradationPolicy{FailStop/DegradeWithExplicitConsent}`、`SyncVerdict`/`evaluate_sync`、非 RT 照会 `ClockSyncStatus`/`ClockGap`/`ClockGapKind`/`SyncConfidence`。
- `ruviform-media-io::derived`: `DerivedStreamProvenance{sources, transforms, clock_relation, error_budget, provenance}` + derived-format 計画 helper。
- `ruviform-audio-core`: `InputStream`/`OutputStream` に `clock_sync_capability()` default method。

### 決定的 scenario / PoC

- `ruviform-audio-test::clock_sync`: `catalog()` が 9 scenario（same-domain control・rate mismatch 48k/44.1k・drift pair ±・jitter・clock jump・epoch reset・observation gap・overload・±2000 ppm stress）を決定的に生成。`run_scenario` は `(engine_frame, InputStamp)` 系列を出力し、独立 oracle（`observe_timing` 系の tick 系列検査・構成 drift の厳密検証）で検証する。
- `ruviform-audio-test::clock_fit`: `Endpoint`/`LeastSquares`/`Windowed`/`AlphaBeta` の推定器 PoC と `relation_from_fit`（f64 fit → 厳密有理数 `ClockRateModel::Tracked` + `ClockRelation::Estimated`、error_budget は有理数モデルの実測残差）。
- `ruviform-audio-test/tests/resample_compare.rs`: `LinearResampler`（f32 streaming）vs `ResamplePlan`（f64 polyphase）の実測比較。

### 計測結果の要約（詳細は ADR）

- 推定器: Batch LSQ が最良（clean <1 ppm、jitter ~0.8 ppm、±2000 ppm 捕捉）。Windowed LSQ は clean drift で w256〜 ~0.4 ppm と有効だが、**jitter 下は window 長に対し非単調で閾値則を持たない**（window sweep 実測: jitter_pair w512→−5.74 / w4096→29.19、overload w1024→−39.26 / w2048→−42.69）→ clean/低 jitter の streaming 候補に限定し jitter 耐性は次 Slice。Endpoint・固定 gain AlphaBeta は計測で棄却。不連続を跨ぐ単一 fit は必ず破綻 → `ClockGap` 駆動の区間分割が必須。
- Resampler: polyphase −116.4 dBFS vs linear −31.2 dBFS。静的有理比は `ResamplePlan` 採用、`LinearResampler` は derived path から除外。drift 任意 ppm は係数表 ~13 MB で非現実的・整数近似は ppm 誤差 → 時変動比 resampler は次 Slice の設計課題。
- 予算: `max_drift_ppm=2000` を提案（clean で <0.75 ppm 実測）。`max_buffer_frames` は windowed の jitter 耐性未解決により**未確定・要実測**。実 backend の timestamp 分解能・delivery ジッタ・真の latency/CPU は未決・要実測。

## Slice 2 追補（2026-12-12）— ClockGap 区間分割パイプライン

Slice 1 の計測で確定した構造的要件「不連続を跨ぐ単一 fit は必ず破綻 → fit 前の区間分割（`ClockGap` 駆動）が必須」を、推定パイプラインとして実装した。対象は `ruviform-audio-test::clock_intervals`（PoC/reference 実装、非 RT）。

- `detect_gaps`: 2 系統の gap 証拠を同一 cut index 空間に解決する — (a) rig/backend が記録した `ClockGap`、(b) `observe_timing` が生 tick 系列から検出する `discontinuities`（`ClockSeek` jump/epoch reset は coverage gap を残さず tick が跳ぶため記録側からは見えない）。`drop_candidates` は `discontinuities` の部分集合、`duplicates` は意図的に cut しない。
  - 記録 gap の cut 解決は**位置ベース**: `at_source_ticks`（coverage が最後に保持された tick = 実際に観測された stamp）と一致する全 sample の直後を cut とする。hole 内の seek が resume tick を破壊するため tick 演算では解決できず、`ticks` span は配置に使わない。runner は `at_source_ticks` を最後に emit した sample の tick に固定し（同 step の seek 宣言順で anchor が未観測値にならない）、open〜close の間に `ClockSeek` が入った記録は `ticks=u64::MAX`（不明）を正直に記録する — 反転しない前方 seek でも見かけ上もっともらしい誤 span になるため。anchor が観測 tick に一致しない記録（`u64::MAX`・外部 producer の異なる意味論）は cut を出さず、timing cut が backstop — この残存 miss リスクは module doc に明記する。
  - 区間保証の残る限定（ADR D1 と同じ3点）: (a) 上記の anchor 不一致記録 gap は fit が hole を跨ぎうる; (b) `observe_timing` の discontinuity は interval ≥ 2×median または負のみ — **median 以上 2×median 未満の前方跳躍も timing cut にならない**（小さい seek 全般が不可視）; (c) `ClockRateModel::Tracked` の `valid_from`/`valid_until` は数値 tick window で epoch 識別子を持たず、epoch reset で再利用される tick 値は区間を跨いで見分けられない — epoch 同一性は consumer が `ClockSyncStatus::epoch` で判断する責務。
- `fit_intervals`: 検出した cut で系列を gap-free 区間に分割し、各区間を既存 `fit_samples`+`relation_from_fit` で独立 fit。各 `IntervalFit` は sample range・fit・`ClockRelation::Estimated`（`Tracked` validity window はその区間の tick のみをカバー）・区間を開いた `ClockGap`（`opened_by`）を保持する。
- 実測（`interval_catalog_report`、`cargo test -p ruviform-audio-test --lib clock_intervals::tests::interval_catalog_report -- --nocapture` で再現）: clock_jump d1 は全区間 LSQ +312 500 ppm/最大残差 18 280 frame → 2 区間とも 0.00 ppm・`error_budget=1`。epoch_reset d1 は −749 349 ppm/229 530 frame → 同様に 0.00 ppm・`error_budget=1`。observation_gap d1 は記録 gap と tick 観測の 2 証拠が同一境界（cut_index=2400）に一致。jitter・rate mismatch・clean drift では cut 0・単一区間を維持（回帰確認）。2 sample 未満の区間は `fit: None` で正直に報告する。
- 残件: jitter 耐性推定器、drift 追従 resampler、`ResamplePlan` streaming overlap、実 2-Device capability 実測は ADR の Leftover に継続記録。区間分割パイプライン自体の製品化（media-core への昇格・ streaming 化）は jitter 耐性推定器の決定と併せて判断する。

## Slice 3 追補（2026-12-12）— jitter 耐性 streaming 推定器 PoC

ADR Leftover 4 の前半「jitter 耐性を持つ streaming 推定器の設計（jitter モデル化・重み付け・実効平均化、または batch LSQ の streaming 近似）」に対応。対象は `ruviform-audio-test::clock_fit`（PoC/reference 実装、非 RT）。

- `OnlineLeastSquares`: West-style 再帰の重み付き十分統計量による O(1) state online LSQ。`lambda = 1.0` は batch LSQ の厳密等価（全 9 scenario で `drift_ppm_est` 一致を実測）、`0 < lambda < 1` は push ごとに古い pair の重みを `lambda` 倍する指数 forgetting で実効 memory ~`1/(1−lambda)` pairs。`EstimatorKind::Online { lambda }` として `fit_samples`/`fit_intervals` にそのまま載る。NaN・退化入力は `None`、`reset()` で累積状態を破棄。
- 計測（`forgetting_lambda_sweep_report` / `online_convergence_report` / `estimator_catalog_report`、`cargo test -p ruviform-audio-test --lib <name> -- --nocapture` で再現）:
  - forgetting の drift 誤差は実効 memory に対し**滑らかだが単調ではない** — この計測 sweep（VirtualClock の単一の決定的 jitter 実現 × eff~256-8192+cumulative の有限 λ grid）では windowed の window/jitter 周期 aliasing による壊滅的破綻（w512 の drift_ppm_est −5.74 vs 真値 +30）は**観測されなかった**が、aliasing が構造的に起きない証明ではない。最適 λ は scenario 依存: jitter_pair d0（真値 +30 ppm）は最長 memory が最良で cumulative 0.84 ppm に漸近（eff256→10.8・eff1024→2.2・eff2048→1.2 ppm）、overload d0（真値 −40 ppm）は eff~2048 で最小 0.30 ppm の後 cumulative 1.84 ppm に**悪化**、drift_pair d0（+120 ppm・clamp plateau）は eff~512 で最小 0.32 ppm の後 cumulative 4.34 ppm に**悪化**（plateau の履歴が長いほど効く）、drift_pair d1（−80 ppm・clean）は eff~2048-4096 で ~0.0-0.07 ppm、drift_stress（±2000 ppm・clean）は全 λ で ≤0.01 ppm。したがって λ=1.0 を参照既定としつつ bounded memory 採用時は対象条件での sweep が前提 — 「memory 予算から λ が直接決まる」わけではない。
  - jitter 耐性の下限は観測 span: prefix 計測で jitter_pair d0 は n=256/512 で逆符号（−33.4/−2.2 ppm、真値 +30）→ n=1024 で正符号 23.8（誤差 6.2）→ n=4096-4800 で誤差 0.4-0.8 ppm。overload d0 は n=256 で逆符号 +79.6 → n=512 で正符号 −13.5 → n=4800 で cumulative 誤差 1.84 ppm（なお改善途中）・forgetting λ=0.9995 で 0.27 ppm。clean の drift_stress は n=256 で既に ≤0.4 ppm。catalog jitter（±3-8 tick・1 ms 観測）では正符号 ~0.5-1 s・~1 ppm 級 ~4-5 s が目安で、重い jitter では ~1 ppm 未達もありうる（overload cumulative は 1.84 ppm で頭打ち気味 — bounded memory の方が良い結果を出しうる）— 単一の必要 span 数は jitter 振幅・推定器・目標精度の関数。
  - 副次効果: forgetting は履歴の病的領域の影響を減衰 — drift_pair d0 のゼロ clamp plateau による batch LSQ の ~4.3 ppm 悪化が eff~512 で +0.32 ppm まで回復（ただし同じ機構が長 memory での悪化を生む — 上記の非単調性の裏返し）。
  - discontinuity またぎは online 系でも batch と同じく破綻（clock_jump/epoch_reset d1 で同オーダーの破綻値）→ Slice 2 の区間分割は推定器非依存で必須。`fit_intervals` + `EstimatorKind::Online` の 2 区間 clean 分割を `online_estimator_composes_with_interval_splitting` で確認。
- 正直な限定: 計測は VirtualClock の決定的 jitter（mix64・period 固定・振幅 ±3/±8 tick）**単一実現**のみ — jitter スペクトル一般・実 backend の timestamp 分解能/delivery ジッタへの保証ではない。λ 既定値・適応/選択規則・forgetting の validity window 意味論（`used_range` は全区間を主張するが実効重みは末尾 ~1/(1−λ) pairs）は製品化判断として未決。
- 残件: λ 選択規則・推定器の製品化判断（media-core 昇格の是非）、drift 追従 resampler、`ResamplePlan` streaming overlap、実 2-Device capability 実測、`max_buffer_frames`/`max_latency_frames` の確定値は ADR の Leftover に継続記録。

## Slice 4 追補（2026-12-12）— `ResamplePlan` streaming overlap 管理

ADR Leftover 3「`ResamplePlan` block-wise → streaming overlap 管理の RT 経路実装（bounded history の実測 CPU/latency）」に対応。対象は `ruviform-numeric::resample`（RT-suitable 層）。

- `StreamingResampler`: `ResamplePlan::streaming(max_input_block)`（`Result` 返し — 履歴容量の checked 算術と `Vec` 確保上限 `isize::MAX` byte 換算を超える `max_input_block` は `Error::InvalidValue("length")` で拒否し、`with_capacity` の capacity-overflow panic に到達しない）で構築する block 分割駆動状態。`push(input, out)` は emit 可能分（全 tap の入力 index が受信済みの出力）だけを逐次生成し、`finish(out)` が末尾の残りを未来側ゼロ拡張で埋める。`push_capacity`/`pending_output_len` で必要な `out` 長を事前に問い合わせられ、契約違反（入力超過・`out` 不足・finish 後 push）は状態を変えず `Error::InvalidValue` で失敗する。恒等 rate は FIR を通さず `resample_into` と同じく複製。
- overlap 管理: 内部履歴は `[f(next_out) − radius, seen)` の入力 window に有界 — quiescent 時 `≤ 2·radius`、push 中は `+ max_input_block`（容量は `max_input_block + 2·radius + 8` sample に事前確保、超過時は `"capacity"` で正直に失敗し暗黙再確保しない）。`history_len()` で保持量を観測可能。emit 可能境界は `f(n) + radius < seen`（`f(n) = ⌊n·down/up⌋`）を有理数 ceil で厳密に算出。
- 等価性: `resample_into` と `StreamingResampler` は位相計算（`center_phase`）・FIR 評価（`fir_output`）・両端ゼロ拡張規則を共通 helper に集約 — 同一入力列の block 分割出力は one-shot と **bit 単位で一致**（`to_bits` 比較で `+0.0`/`-0.0`・NaN payload の区別も含めて検証）。検証は `streaming_matches_oneshot_bit_exact`（6 rate 対 × 系列長 1-2048 の radius 境界またぎを含む 10 長 × block 1/7/64/512/4096 の有限組合せ）— 一般の block 分割・長さへの証明ではない。
- RT: `push`/`finish`/`reset` と各 query は alloc なし・有界で `lib.rs` の `rt_tests` no-alloc lane に登録済み（`assert_no_alloc` で検証）。構築（`ResamplePlan::streaming`）のみ non-RT — 履歴 buffer を確保する。`streaming_reports_cost_and_bounds` が費用を `--nocapture` で報告: debug profile・単一実行で 44.1k→48k・1 s・512 sample block（87 push）one-shot 93.0 ms / streaming 81.5 ms（ratio 0.876）・max history 64 sample（512 B）・履歴 capacity 584 sample・plan 表 83 200 B — **debug・単一実行の指標値であり RT 予算の証拠ではない**。
- 残件: drift 追従（時間変動比）resampler の設計 — `StreamingResampler` は静的有理比のみを扱うため、variable-step/2 段構成の設計はこの型を土台に別 Slice で行う。λ 選択規則・推定器製品化・実 2-Device capability 実測・`max_buffer_frames`/`max_latency_frames` 確定値は ADR の Leftover に継続記録。
