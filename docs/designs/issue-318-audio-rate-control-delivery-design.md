---
id: "DESIGN-Rf318AudioRateControlDelivery01"
type: "design"
status: "draft"
lifecycle: "draft"
title: "Issue #318 Audio-rate / Sample-accurate Generic Control Delivery Capability — product-neutral contract design"
created: "2026-12-11"
updated: "2026-12-11"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/318"
    - "https://github.com/scarecrow173/synvelis/issues/138"
    - "https://github.com/scarecrow173/ruviform/issues/316"
  references:
    - "docs/designs/issue-186-param-control-events.md"
    - "docs/designs/issue-186-param-control-events-detailed.md"
    - "docs/designs/rf1200-scheduled-control-contract.md"
    - "docs/designs/rf1225-control-rounding-contract-judgment.md"
    - "docs/adr/parameter-control-events-contract-placement-and-deferral-of-generic-control-grap.md"
    - "docs/adr/realtime-contract-and-verification-policy.md"
    - "docs/adr/offline-determinism-scope.md"
metadata:
  issue: 318
---

# Issue #318 Audio-rate / Sample-accurate Generic Control Delivery Capability — product-neutral 契約設計

## Context

Issue #186/#190/#196/#307 と後続の rf#1200/rf#1225 が確立した control 配送経路は、`TransportPlan<EventKind>` → `TransportScheduler` → `build_call_event_list` → process-start-relative `EventList`（整数 `frame_offset: u32`、block 内非減少）→ `PluginEndpoint::process` である。payload は `EventKind::ParamValue(ParamEvent{param_id, value: ParamValue})` で、`ParamValue` は有限 `f64 ∈ [0.0, 1.0]` の正規化値。write 可否は `ParamWriteMeans::{TimedEvent, BlockBoundary, Immediate, PerNote}` × `ParamFlags` の `check_param_write` が判定し、`ParamWriteRejection::UnsupportedPrecision` は capability 合成用に予約済み（現行 producer なし）。backend 別の正直な能力は `AdapterCapability.param_event_precision`（L0/L1 `Verified`、CLAP/VST3 `Declared`）が担う。

rf#1225 の判定が本 Issue の出発点を固定している: 現行配送は **frame grid に量子化された sample-accurate event** を持ち、足りないのは **sub-frame exactness・rounding provenance・audio-rate continuous control の表現**である。同判定は activation evidence の最低要件（対象 scenario・精度/budget/更新頻度/同時 event 数/RT cost・exact rational scheduling と audio-rate continuous control の区別・rounding collision 要否・offline/live 同一精度要否）と、「activation 後の設計は additive・`reserved` 暗黙利用禁止・capability negotiation なしの高精度配送を Verified と宣言しない」を既に定めている。ここでの activation は旧 Issue 本文の Activation Gate を指す — 改訂後は Gate 自体が廃止されたが、実測要件の中身は本 Issue の PoC/検証 Slice が引き継ぐ。

Issue #318 は Synvelis AUT-F04 #138（Audio-rate Modulation / Delayed Control Feedback）の汎用部分を扱う。旧本文の Activation Gate・Consumer 実需/実証待ち・Future/Deferred 着手制限は 2026-12-11 改訂の Issue 本文（POLICIES.md §1〜§5 準拠）で廃止され、設計 Slice に留まらず RF 内 Test DSP/Test Plugin による Scenario 定義・Frame offset/Clock Epoch/CPU/Memory/RT/Latency/Jitter/Offline 精度の予算策定・Param Ramp/Event Chunks/Per-sample Buffer の PoC/Benchmark 比較・型/ABI/Rate Conversion/Smoothing/Quantization の確定・`Capability{sample_accuracy, max_rate, framebase, latency, precision, resource_budget, supported_domains}` の非 RT 準備/RT activation/receipt 接続・実装と決定的 Fixture + 正規 ABI Test Plugin による検証まで、本 Issue で独立して進める。旧本文・コメントの Activation 待ち記述は履歴であり現行の着手条件ではない。**本書はその最初の Slice である契約設計を担う。** 測定依存項目（対象 Parameter 種別・CPU cost・latency/jitter 許容値・Scenario・内部経路選択・budget 数値）は「未決・要実測」として Deferred Design Concerns に列挙し、本 Issue の PoC/ADR/実装/検証 Slice で解消する。

再利用する既存語彙（新規の時刻・世代・能力正本は作らない）:

- `ruviform-media-core::transport_schedule`: `MediaTime`/`TimeBase`/`EngineFrame`/`ClockEpochId`/`TransportGeneration`/`PlanGeneration`/`TempoMapRevision`/`LoopOccurrence`、`TransportPlan<P>`/`ScheduledEvent<P>`/`TransportPlanBuilder`（`frame_base: TimeBase`）、`TransportSpan`/`SpanContext`、`event_engine_frame`/`span_event_window`/`event_generation_matches`、`BlockContract{min_frames, max_frames, in_block}`/`CallPartition`、`DeliveryPolicy::{Exact, Degraded}`/`ApplyDegradation`/`RejectReason`/`AppliedReceipt`/`ScheduleFault`/`ScheduleBudget`
- `ruviform-plugin-core`: `Event{frame_offset, kind, reserved}`/`EventKind::{ParamValue, Midi}`/`EventList`（整列・offset 境界・zero-frame flush）/`sort_events_by_frame_offset`/`merge_call_events`/`MAX_MERGE_SOURCES`、`ParamEvent`/`ParamValue`/`ParamId`/`ParamInfo`/`ParamFlags`（`AUTOMATABLE`/`MODULATABLE`/`STEPPED`/`READONLY` 等）、`ParamWriteMeans`/`ParamWriteRejection`/`check_param_write*`/`TimedParamEvent`/`coalesce_param_events_latest`、`transport_bridge`（`build_call_event_list`/`call_transport_info`/`calls_for_span`/`chase_span_events`）、`param_snapshot`（`CapabilityGeneration`/`ParameterEnumerationStatus`/`ParameterIdLineage`）
- `ruviform-audio-plugin-bridge`: `AdapterCapability`/`CapabilityLevel::{Verified, Declared, Unknown, Unavailable, Unsupported}`/`Backend::{L0, L1, Clap, Vst3}`、`TargetId`/`ParamBinding`/`ParamTargetTable`/`TargetResolution`、`ParamDispatchLedger`/`DispatchStage`/`DropReason`/`ParamValueObservation`、`NodeReport`、`PluginNodeControl`（rf#1200 scheduled group・`FrameBaseMismatch`/`check_frame_base`/`AttachConfig::frame_base`）
- `ruviform-media-core::timed_input`/`observe`: `ClockDomainId`/`InputStamp`/`ClockAnchor`/`map_stamp_to_frame`、`TimestampProvenance`/`MediaTimestamp`/`TickTimestamp`/`observe_timing`（rate domain・provenance 語彙の既存正本）

## Scope

### In Scope

- Control-rate event / Sample-accurate event / Audio-rate control stream を product-neutral に区別する配送精度クラスの契約語彙
- 既存 block-rate/frame-offset 経路との境界 — additive のみ・既存契約の破壊・意味変更なし
- Parameter smoothing（補間則）と quantization（stepped/enumerated）の型付き契約
- Issue 指定の `Capability{sample_accuracy, max_rate, framebase, latency, precision, resource_budget, supported_domains}` を非 RT 準備・RT activation/receipt に結び付ける交渉契約（既存 `CapabilityLevel` 誠実度モデル上の骨格）
- RT noalloc/no blocking・bounded buffer・defined overflow の契約
- Offline exact vs RT live の精度扱いの区別（`DeliveryPolicy` と別軸の値精度・provenance）
- 契約型の骨格（型シグネチャ・variant・doc 契約）の設計文書内定義。crate への実装・最終命名は次 Slice

### Out of Scope

- 実装コード（型の crate 配置確定・関数実装・テスト）。本書は契約設計のみ
- 内部経路の選択 — Param Ramp / Event Chunks / Per-sample Buffer の最適形と Max CPU/Memory budget は Issue 指定どおり PoC 実測後に確定（未決・要実測）
- 採用 backend/adapter の決定、ramp/補間アルゴリズム選択、`max_rate`/latency/jitter の数値 — 全て未決・要実測
- PoC/Benchmark 計測・予算数値の確定・実装・検証の実施 — 本書の契約確定後に本 Issue の後続 Slice（ADR・実装・検証）で行う作業項目。旧 Activation Gate は改訂済み本文で廃止されており、外部 Gate 待ちの項目は存在しない
- Synvelis の LFO/Envelope/Macro/Automation Mode/Write policy/Undo/VCS 意味論 — crate に持ち込まない
- RF-GRAPH-F01 #316 の Delayed Feedback 汎用 Loop 契約 — 別 Gate。audio-rate input の本設計は feedback 完成を待たない
- 既存 #186/#190/#196/#307/#1200 契約の変更 — `Event`/`EventKind`/`EventList`/`ParamValue`/`ParamWriteMeans`/`AdapterCapability` 既存行の意味は不変

## Design Decisions

### D1. 契約の配置と依存方向

新規 crate は作らない（ADR-034Q の先例・第二 consumer 未実証）。既存 DAG の境界に沿って 3 層に分ける:

| 層 | crate | 責務 |
| --- | --- | --- |
| 時刻・世代 identity | `ruviform-media-core`（`transport_schedule`/`timed_input`） | `MediaTime`/`EngineFrame`/`ClockEpochId`/`frame_base`/`BlockContract`/`DeliveryPolicy`/`ClockDomainId`/`TimestampProvenance` — 唯一権威のまま不変 |
| 中立 wire 契約 | `ruviform-plugin-core` | 配送精度クラス・audio-rate stream 区間契約・補間則・量子化 metadata・write 手段拡張の `Copy` 値型と純粋関数のみ。device/consumer 非依存 |
| consumer 機構 | `ruviform-audio-plugin-bridge` | `AdapterCapability` additive 行・stream binding・dispatch ledger 拡張・node process path の bounded 供給 |

依存方向は `media-core` ← `plugin-core` ← `bridge` ← consumer のまま。stream の位置は必ず `MediaTime`→`position_ticks`→`event_engine_frame` の既存変換を通り、独自の時刻座標・第二の position 権威を作らない。`Event::reserved` を provenance/高精度 payload に暗黙利用しない（rf#1225 確定ルール — 必要なら additive metadata として別途設計）。

### D2. 配送精度クラスの区別 — 「sample-accurate」の分解

Issue が要求する「能力の区別」を、曖昧な "sample-accurate" のまま扱わず精度クラスとして型化する。既存語彙との対応を固定する:

```rust
/// control 値が plugin に届く精度クラス — product-neutral 語彙。
/// 「sample-accurate」という語は本 enum のどの class を指すかを
/// 必ず名指しで修飾する（未修飾の sample-accurate 主張を禁止）。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ControlDeliveryClass {
    /// ブロック先頭のみ有効な block-rate 更新。
    /// 既存 `ParamWriteMeans::BlockBoundary`（offset 常時 0）と同一経路。
    BlockRate,
    /// `EventList` の整数 `frame_offset` による frame 単位の時刻付き
    /// 配送。plugin 標準が "sample-accurate" と呼ぶのは通常この class
    /// を指す。`param_event_precision: Verified` が認定するのは
    /// この class のみであり、audio-rate を意味しない。
    FrameAccurateEvent,
    /// フレーム内/sub-frame または per-sample の連続値配送
    /// （audio-rate control stream）。capability `Verified` のみが
    /// 有効化し、要求は型付き拒否または明示 consent 付き降格。
    AudioRateStream,
}
```

対応表（既存型 → class）:

| 既存の型・行 | class | 備考 |
| --- | --- | --- |
| `ParamWriteMeans::BlockBoundary` / offset 0 write | `BlockRate` | automation 保証なしの既存経路・不変 |
| `ParamWriteMeans::TimedEvent` / `EventKind::ParamValue` in `EventList` | `FrameAccurateEvent` | `frame_offset: u32` は整数 frame — sub-frame なし |
| `AdapterCapability.param_event_precision` | `FrameAccurateEvent` の backend 別 Verified/Declared | audio-rate 行ではない・改名も再解釈もしない |
| （新規）audio-rate stream 区間 | `AudioRateStream` | 本設計の追加分・capability gate 付き |

規則:

- **語彙の衝突を固定**: 既存 doc/code が "sample-accurate path" と呼ぶ `TimedEvent` は `FrameAccurateEvent` である。本 Issue 以降、"sample-accurate" を名乗る契約・capability・receipt は必ず `ControlDeliveryClass` の variant で修飾し、`FrameAccurateEvent` を `AudioRateStream` と読み替えない。
- **write 手段の additive 拡張**: `ParamWriteMeans` は `#[non_exhaustive]` のため `AudioRateStream` variant を additive に追加できる（骨格）。`check_param_write(info, means)` は flags のみを見る現行 signature を維持し、precision floor の判定は consumer/bridge 層の capability 合成（issue-186 detailed §1 の照会経路）が行う — 単一 param の flags 判定と backend capability 判定を混ぜない。
- **拒否語彙の接続**: precision 要求が capability 未満の場合の typed rejection は予約済み `ParamWriteRejection::UnsupportedPrecision` を producer として使う（新 variant を増やさない）。`Unsupported`/`Unknown`/`Declared` は supported 扱いしない既存規則を継承。

### D3. Audio-rate control stream の契約形 — 内部表現は未決

stream を「区間（segment）」の列として契約化する。内部符号化（Param Ramp / Event Chunks / Per-sample Buffer）は Issue 指定どおり PoC 実測で確定するため、本骨格は**全候補が満たすべき契約面だけ**を固定する:

```rust
/// audio-rate control stream の 1 区間 — 対象・位置範囲・rate domain・
/// 値関数・provenance を束ねる契約単位。wire/内部表現は未決
/// （Deferred Design Concerns 参照）であり、本型は表現非依存の
/// 契約面のみを定義する。
pub struct ControlStreamSegment {
    /// 対象 param — 既存 `ParamId`/`TargetId` binding に従う。
    pub target: ParamId,
    /// 区間の開始・終了の絶対位置。`ScheduledEvent.position` と同じ
    /// `MediaTime` + `ClockEpochId` + plan `frame_base` の identity
    /// 機構を再利用し、独自座標を持たない。
    pub start: MediaTime,
    pub end: MediaTime,
    /// stream 自身の rate domain（`ControlRateDomain`）。
    pub domain: ControlRateDomain,
    /// 区間内の値関数（端点 + 補間則 + 量子化 — D4）。
    pub shape: ControlShape,
    /// plan/activation 世代 binding — 既存 `PlanGeneration`/
    /// `TransportGeneration` の stale 規則をそのまま適用する。
    pub plan_generation: PlanGeneration,
}
```

`ControlRateDomain`（`#[non_exhaustive]`、骨格）— stream の tick が住む rate/time 座標:

| variant | 意味 |
| --- | --- |
| `TransportFrame` | transport frame domain — `EngineFrame`/`MediaTime` tick と同一座標。既存 plan 機構と整合し最も素直 |
| `AudioSample` | audio sample domain — process callback のサンプル index 座標。per-sample 評価を要する domain で、block 分割・`BlockContract` との整合規則が実測依存 |
| `DeclaredControlTick` | consumer 宣言の control tick rate — 単位・換算規則は未決・要実測。換算は `MediaTime`/`TimeBase` の有理数経路のみ（f64 seconds 中間表現禁止・rf#1225 と同規則） |

`ControlShape`（骨格）— 区間の値関数:

```rust
pub struct ControlShape {
    /// 区間両端の正規化値 — `ParamValue` と同じ有限 `f64 ∈ [0,1]`
    /// 規約を継承し、値精度の第二規約を作らない。
    pub start_value: ParamValue,
    pub end_value: ParamValue,
    /// 補間則（D4）。
    pub interpolation: ControlInterpolation,
    /// 適用する量子化規則（D4）。`None` は連続値。
    pub quantization: Option<ParamQuantization>,
}
```

契約規則（内部表現に依らず全候補が守る）:

- **有界性**: 1 block あたりの stream 値/chunk 数は `BlockContract::max_frames` と stream 数上限で有界。容量は activation 時に前倒し確保し、RT で伸長しない。
- **決定性**: 同一 segment + 同一評価 mode（D7）→ 同一値列。offline/RT の replay 性はこの決定性に依る。
- **defined overflow**: 供給容量超過は `EventScratchOverflow`/`EventBudgetExceeded` と同型の defined fault であり、silent 打切り・暗黙間引きをしない（`merge_call_events` の `truncated` 計数と同じ「失われ方を見せる」規則）。
- **世代・epoch**: plan/transport/`ClockEpochId`/`frame_base` の stale 規則は既存イベントと同一 — `StaleGeneration`/`StaleParamEvents`/`PlanReplaced`/`InvalidEpoch`/`ApplyInPast`/`FrameBaseMismatch` を再利用し、audio-rate 専用の並行 stale 語彙を作らない。
- **表示の誠実さ**: stream が実際に届けられる精度は `ControlDeliveryClass` で名指し、`FrameAccurateEvent` 到達を `AudioRateStream` Pass と表示しない。

### D4. Smoothing / Quantization の型付き契約

**補間則（smoothing）** — host/plan が ramp を生成し、plugin/adapter が宣言則で適用する分担を型で固定する:

```rust
#[non_exhaustive]
pub enum ControlInterpolation {
    /// zero-order hold — 区間開始値を保持。既存 `EventList` の
    /// same-offset last-wins 意味論と同じ「離散適用」クラスであり、
    /// 最も安価な honest な既定候補。
    Step,
    /// 区間両端の線形補間 — ramp の代表形。評価コストは未計測。
    Linear,
    // Spline/指数等の追加則は需要と実測後に additive 追加。
    // 則の追加は wire 互換を壊さない範囲で行う。
}
```

規則:

- **則は segment が明示**: `ControlShape.interpolation` が唯一の権威。plugin/adapter が未対応則を別則で近似・silent fallback しない — 未対応は defined rejection（D5 の consent ポリシー経由）。
- **smoothing の所有境界**: ramp *生成*（区間列・端点・則の決定）は非 RT の consumer/plan 責務。plugin 側の内部 filter を契約が保証するとは主張しない — plugin が追加 smoothing を持つ場合はその能力を別途 capability として正直に宣言する。
- **`STEPPED`/`MODULATABLE` との関係**: `ParamFlags::STEPPED` は「量子化規則が param 提供側責務」の既存宣言を継承する。audio-rate stream は連続値を運ぶため、stepped param への適用は下記の量子化契約を通る。

**量子化（quantization）** — 中立層は規則を捏造せず、報告値として運ぶ:

```rust
#[non_exhaustive]
pub enum ParamQuantization {
    /// 連続値 — 量子化なし（既定）。
    Continuous,
    /// 等ステップ量子化 — `steps` は規格/param 提供側の報告値。
    Stepped { steps: u32 },
    /// 列挙値 — legal values 本体は報告 metadata 側で運び、本 variant
    /// は種別のみを表す骨格（bounded list 等の payload 形状は実装
    /// slice で確定）。legal values は重複なし昇順を契約とする。
    Enumerated,
}
```

規則:

- **報告値であり推測値ではない**: `ParamQuantization` は `ParamInfoOwned`（post-attach snapshot row）拡張の *報告* metadata で、backend が報告しない場合は `None`。静的 `ParamInfo` 表は pub field 追加が downstream の struct literal を破壊するため field を持たず、`From<&ParamInfo>` fallback は `None` を報告する（報告経路は snapshot row に集約）。VST3 `stepCount`/`kIsList`・CLAP `IS_STEPPED`/`IS_ENUM` の adapter surfacing は slice8 で実装済み（wire v18、CLAP `IS_STEPPED` 単独は count 非報告のため `None` のまま — 種別は `ParamFlags::STEPPED` が担う）。
- **consumer 側量子化の既存経路を維持**: 中立基盤は規則を知る consumer が write 前に量子化する既存方針（issue-186 detailed §1 `STEPPED` 節）を変えない。audio-rate stream についても、consumer が報告済み規則で事前量子化した segment を送るか、規則不明・非対応なら typed rejection とする。
- **plugin 側 silent 量子化の禁止**: adapter/plugin が独自に値を丸めることは、その丸め則を capability/provenance に明示した場合のみ許容。無言の量子化を `FrameAccurateEvent`/`AudioRateStream` の Verified 精度に含めない。

### D5. Capability 交渉 — 非 RT 準備 → RT activation/receipt

Issue 指定の `Capability{sample_accuracy, max_rate, framebase, latency, precision, resource_budget, supported_domains}` を、既存 `CapabilityLevel` 誠実度モデル上の構造化照会として骨格化する:

```rust
/// backend/adapter が非 RT 照会で報告する audio-rate control 配送
/// capability。数値項目は実測で確定するまで `Option`/`Unknown` で
/// あり、未計測値を `Ok(0)` や推定値で埋めない。
pub struct ControlDeliveryCapability {
    /// per-sample/sub-frame 連続値配送（`AudioRateStream` class）。
    /// `AdapterCapability` の additive 行に相当。
    pub audio_rate_delivery: CapabilityLevel,
    /// frame-accurate event 経路 — `param_event_precision` と同じ
    /// 行を参照し、再宣言・再解釈しない。
    pub frame_accurate_events: CapabilityLevel,
    /// 対応 rate domain — `ControlRateDomain` の部分集合。
    pub supported_domains: DomainSupport, // 骨格: bitset/enum set、実装で確定
    /// stream 更新 rate の上限 — 単位・値は未決・要実測。
    pub max_rate: Option<RateBudget>,     // 骨格
    /// control 配送に伴う追加 latency（frame 数）— 報告不能は `None`。
    /// VST3 `getLatencySamples` 未接続の既知 gap と同じ正直さ。
    pub latency_frames: Option<u64>,
    /// 到達可能な精度クラスの上限（D2 `ControlDeliveryClass`）。
    pub precision: ControlDeliveryClass,
    /// RT resource budget — 1 block あたり最大 stream 数・値数。
    /// 実測で確定するまで具体値を主張しない。
    pub resource_budget: ControlResourceBudget, // 骨格
}
```

交渉フロー（rf#315 D5 と同型の floor/consent 構造を採用）:

```rust
/// consumer が宣言する配送要求 — 非 RT 準備で一度だけ確定する。
pub struct ControlDeliveryRequest {
    /// 要求する最低精度 class（`AudioRateStream` > `FrameAccurateEvent`
    /// > `BlockRate` の順序付けは契約で固定）。
    pub required_class: ControlDeliveryClass,
    /// 必要な rate domain と補間則の下限。
    pub required_domain: ControlRateDomain,
    pub required_interpolation: ControlInterpolation,
    /// 宣言 budget（値数・rate・許容 latency）。
    pub budget: ControlResourceBudget,
    /// 要件未達時のポリシー。
    pub on_degrade: ControlDegradationPolicy,
}

#[non_exhaustive]
pub enum ControlDegradationPolicy {
    /// 要件未達は FailStop — typed rejection で停止。
    /// block 精度への暗黙降格は存在しない。
    FailStop,
    /// consent 済みの低下のみ許容して継続。低下内容は
    /// provenance/ledger に記録される（silent degrade なし）。
    DegradeWithExplicitConsent(ControlConsent),
}

/// 明示 consent — degraded 継続に必要な consumer の宣言（骨格）。
/// 許容する低下は「どの class へ・どの誤差上限で」降りるかを型で
/// 保持し、silent degrade を構造的に排除する。
pub struct ControlConsent {
    /// 許容する低下写像（例: `AudioRateStream → FrameAccurateEvent`
    /// の離散化、`→ BlockRate` の block 先頭値のみ）。
    pub allowed_downgrades: DowngradeSet, // 骨格: enum set/bitset、実装で確定
    /// 許容する値・位置の誤差上限（frame/sub-frame 単位・実測で確定）。
    pub max_error: Option<ErrorBudget>,  // 骨格
}
```

規則:

- **FailStop が既定**: `ControlDeliveryRequest` を出さない consumer は既存の `TimedEvent`/`BlockBoundary` 経路のみを使い、audio-rate 能力を主張しない。
- **降格は列挙制**: `DegradeWithExplicitConsent` が許すのは `AudioRateStream → FrameAccurateEvent`（区間を離散 event 列へ写像）または `→ BlockRate`（block 先頭値のみ）の**明示された写像**のみ。写像は情報を失うため、consent は許容低下種別・誤差上限を型で保持し、provenance/ledger に残る。
- **activation/receipt への結合**: capability 照会は非 RT 準備（attach/plan build）で行い、結果は `AdapterCapability` 行・plan/activation の provenance・`AppliedReceipt`/`NodeReport`/dispatch ledger の投影に結び付く。`Dispatched` が deterministic projection である既存の誠実さ規則を audio-rate にも適用し、plugin 側到達確認を主張しない。
- **`Exact` の制限**: 実 `Timebase` 未検証の `Exact`/sample-accurate 表示を禁止 — `frame_base` 一致（`FrameBaseMismatch`）・`ClockEpochId` 一致・有理数変換経路（`MediaTime`/`TimeBase`）の検証を経た場合のみ exact を名乗れる（rf#1225・`PositionUnrepresentable`/`UnsupportedExactTransport` の既存機構を再利用）。

### D6. RT 契約

- **RT path が運ぶもの**: activation 時に前倒し確保した bounded per-block chunk/値 window（`BlockContract::max_frames` × stream 数上限で sizing）、区間評価 state（`Copy`/POD の position cursor・現在値・slope）、既に `EngineFrame` へ解決済みの位置。全て scratch/参照渡し。
- **非 RT に限定するもの**: `ControlStreamSegment`/`ControlShape` の構築、`ControlDeliveryCapability`/`ControlDeliveryRequest`/consent の解釈、`ControlDeliveryCapability` の provenance 組立、stream buffer の（再）確保、plan install/vault 管理。
- **noalloc/no blocking**: callback 内での stream 構築・alloc・I/O・無制限待機・lock を禁止（realtime ADR と同規則）。区間数・値数は activation 時の上限で有界。
- **defined fault**: 供給容量超過・未対応則・stale 世代は全て typed report（`NodeReport` 系）であり、silent drop/近似適用をしない。`ParamDispatchLedger` と同型の観測 stage（Scheduled→Dispatched→Dropped/Reported/Unavailable）を stream 値列へ拡張するか兄弟 ledger とするかは実装 slice で確定 — いずれにせよ「送信予定/送信確定/報告値/照会不能」の区別は維持する。
- **評価コスト**: per-sample 評価は `max_rate × block_frames` で有界だが、その上限値・実測 CPU cost は未決・要実測。測定なしに budget 数値を契約へ書き込まない。

### D7. Offline exact vs RT の扱い

- **`DeliveryPolicy` は不変**: `Exact`/`Degraded` は transport discontinuity の物理 call 境界への配置ポリシーであり、audio-rate の値精度とは別軸。本設計はこの軸を増やすだけで `DeliveryPolicy` の意味を変えない。
- **値精度の mode を provenance に刻む**: offline render は authored `ControlShape` を宣言精度で評価できる（wire 量子化を経ない高精度経路を *選択肢* として持てる）が、live RT は bounded wire 配送を使う。同一 segment 定義・同一評価 mode → 決定的 replay、異なる mode は**宣言上区別される別 mode** であり、黙って混在させない。
- **offline/live identity の解釈（rf#1225 を継承）**: 「同じ stream 定義を同じ評価 policy で評価すれば同じ値列」という再生性であり、offline が live より高精度になる契約ではない。精度差がある場合は mode 名と誤差上限を provenance に記録する。
- **`offline_render` capability との関係**: 既存 `AdapterCapability.offline_render` の scoped `Verified`（rf#1071 fixture 範囲）は audio-rate stream の offline 等価性を含意しない — audio-rate の offline exactness は別 capability/別証拠として扱い、byte-only save や state verb から導かない。

### D8. 不変条件（honesty rules）

1. **暗黙降格の禁止**: audio-rate 要求が capability 未満の target に対し block 精度へ黙って落とさない — typed rejection か `DegradeWithExplicitConsent` の明示写像のみ。
2. **精度主張は Verified のみ**: `Declared`/`Unknown`/`Unavailable`/`Unsupported` を supported 扱いしない。`param_event_precision`（frame-accurate）を audio-rate の証拠に流用しない。
3. **未検証の `Exact`/sample-accurate 表示の禁止**: `frame_base`/epoch/有理数 timebase の検証なしに exact を名乗らない。`Event::reserved` の暗黙利用で provenance を偽装しない。
4. **決定性**: 同一 segment + 同一評価 mode → 同一値列。RT/offline の replay 性はこの決定性の上にのみ主張する。
5. **製品中立**: Synvelis の LFO/Envelope/Macro/Automation Mode/Write policy/Undo を crate に持ち込まない。本契約は control 値配送の generic 品質のみ。
6. **additive のみ**: 既存 `Event`/`EventKind`/`EventList`/`ParamValue`/`ParamWriteMeans`/`check_param_write`/`AdapterCapability` 既存行・`TransportPlan`/`DeliveryPolicy`/`BlockContract` の意味・wire 形状を変更しない。
7. **設計 slice の誠実さ**: 本書は契約設計のみであり、audio-rate 配送の実装・計測済み性能・検証合格を主張しない。測定依存項目は Deferred Design Concerns に隔離し、本 Issue の PoC/ADR/実装/検証 Slice で解消する。旧 Activation Gate は廃止済みであり、本書はそれを現行要件として扱わない。

## Data Flow

```
consumer (non-RT)
  │ ControlDeliveryCapability 照会（attach/plan build 時・一度だけ）
  │ ControlDeliveryRequest{required_class, domain, interpolation,
  │   budget, on_degrade} を宣言 → FailStop or consent 記録付き継続
  │ ControlStreamSegment 構築（MediaTime 位置・shape・quantization・
  │   PlanGeneration/ClockEpochId/frame_base binding）
  │ plan install / activation（vault keep-alive・FrameBaseMismatch 検査）
  ▼
RT callback（PluginNode::process 系・no-alloc）
  │ 物理 call ごとに区間 window を解決（span_event_window 相当）
  │ → bounded scratch へ chunk/値を生成（前倒し確保・伸長なし）
  │ → endpoint.process（wire 表現は未決 — D3）
  │ → plugin/adapter が宣言 interpolation/quantization 則で適用
  ▼
観測（non-RT）
  │ receipt/report/ledger 投影 — Scheduled/Dispatched/Dropped/
  │ Reported/Unavailable の区別と provenance（評価 mode・低下内容）
```

## Non-Functional Constraints

- additive のみ（既存型の signature・wire 形状・意味の変更なし）。`unsafe` 不使用。公開 enum は `#[non_exhaustive]`。API 単位に `**RT contract:**` doc ラベルを付与（既存規約踏襲）。
- cpal/OS 型・エラー・feature を公開 API に露出しない。値・位置は `ParamValue`/`MediaTime`/`EngineFrame` の既存精度規約を継承し、第二の値表現・時刻表現を作らない。
- 全ての「報告不能」「未測定」「未対応」は `Option`/`CapabilityLevel`/`Unknown`/`Incomparable` 系で型表現し、`Ok(0)`・推定値・黙った補完・silent degrade で埋めない。
- 文書のみの変更 — `mise run fmt-check`（prek file hygiene: trailing whitespace・EOF・mixed line endings・YAML/TOML）を Pass させる。Rust test は対象外（POLICIES §5: 文書のみの変更は軽量チェックのみ）。

## Risks and Trade-offs

- **契約が実測なしに複雑化するリスク**: 骨格型と規則のみを定義し、実測依存項目は全て Deferred 表に「未決・要実測」として隔離。内部経路（Param Ramp/Event Chunks/Per-sample Buffer）・アルゴリズム・数値は Issue 指定の PoC/Benchmark 計測後の ADR で決める。
- **"sample-accurate" 語彙の既存使用との混同**: D2 で `ControlDeliveryClass` による修飾を必須化し、`param_event_precision`（frame-accurate）の意味を変えないことで吸収。既存 doc の "sample-accurate path" 表記は `FrameAccurateEvent` と読み替える対応表を本書に固定。
- **capability が常に `Unsupported`/`Unknown` に留まるリスク**: backend が audio-rate 配送を報告・実証できない場合、`FailStop` が既定であり `Incomparable`/`UnsupportedPrecision` が正直な答えになる。これは仕様であり欠陥ではない。
- **consent の誤用（consumer が低下を形骸化）**: consent は許容低下種別・誤差上限を型で保持し provenance/ledger に記録する。記録を無視した consumer の動作は consumer 責務だが、provenance は失われない。
- **`AudioSample` domain と `BlockContract` の整合未決**: per-sample 座標と物理 call 分割の対応規則は実測依存。`TransportFrame` domain を既定の honest 選択肢とし、`AudioSample` は capability Verified のみが要求できる形にする。

## Deferred Design Concerns

| 論点 | 本設計での扱い | 移管先 / 解除条件 | リスク |
| --- | --- | --- | --- |
| 対象 Parameter 種別（audio-rate が必要な param class — 連続/stepped/per-note の別） | **未決・要実測** — 契約は param 種別を区別しないが、対象は RF 内 Test scenario で具体化する | 本 Issue の Scenario/PoC Slice: RF 内 Test DSP/Test Plugin の scenario で対象 param を特定 | 対象外 param に過剰な契約面を作る、または必要 param を逃す |
| CPU cost（per-sample 評価・chunk 生成の実測コスト） | **未決・要実測** — `max_rate × block_frames` の有界形はあるが上限値・実コストは未計測 | Issue 指定の PoC/Benchmark（Param Ramp/Event Chunks/Per-sample Buffer の比較計測）+ 本 Issue の budget 策定 | RT budget 超過で `AudioRateStream` が実用不可 |
| Latency / jitter 許容値（control 配送の追加 latency・許容 jitter） | **未決・要実測** — `latency_frames: Option<u64>` の型はあるが、backend/plugin ごとの実測値と許容差はない | RF 内 Test scenario 実測 + ADR | jitter で補間則の意味が変わる、または latency が scenario 要件を超える |
| 対象 Scenario（RF 内 Test DSP/Test Plugin で定義する modulation scenario・対象 plugin） | **未決・要実測** — 契約は scenario 非依存だが、検証は決定的 Fixture + 正規 ABI Test Plugin を要求 | 本 Issue の Scenario 定義 Slice（synvelis#138 は参考情報・Consumer 需要を前提条件にしない） | 実需要とずれた capability 設計になる |
| 内部経路の選択（Param Ramp / Event Chunks / Per-sample Buffer） | **未決・要実測** — Issue が PoC 計測後の型/ABI 確定を明示。D3 は表現非依存の契約面のみ固定 | PoC 計測 + 後続 ADR | 早期に wire 表現を固定して計測結果と矛盾する |
| `max_rate` / `supported_domains` の数値・単位 | **未決・要実測** — 型は `Option`/骨格で表現するが、rate 単位（per audio frame / per control tick）と上限値は未決 | PoC + 本 Issue の ADR | 単位の取り違えで consumer が誤った budget を宣言する |
| 補間則の追加セット（`Step`/`Linear` 以外） | **未決・要実測/需要** — 需要と実測後に additive 追加。則の追加は wire 互換を壊さない範囲 | 需要確認 + 実装 slice | 則不足で `DegradeWithExplicitConsent` 多用、または過剰な則集合 |
| `Enumerated` の legal values payload（kind のみ報告済み・値一覧の wire/metadata 形状） | **未決・要実測** — slice8 で `ParamInfoOwned.quantization`・VST3 `stepCount`/`kIsList`・CLAP `IS_STEPPED`/`IS_ENUM` の adapter surfacing・snapshot wire v18 は実装済み。`Enumerated` は kind のみ運び legal values 本体は未定義のため materialize は defined skip のまま | legal values payload 形状の確定 + 実装 slice | `Enumerated` param が consumer 側量子化に依存し続ける |
| `AudioSample` domain の block 分割・frame_base 整合規則 | **未決・要実測** — `BlockContract`/`CallPartition` との対応は物理 call 構造に依存 | 実測 + 実装 slice | per-sample 座標が call 境界で不整合を起こす |
| module/型の最終命名・crate 配置の確定 | 骨格のみ — D1 の層分けは確定、具体名は実装 slice | 実装 slice | 低リスク（命名のみ） |

なお、旧本文の Acceptance が要求していた **Activation Gate**（実 Plugin/Scenario 実測・決裁による着手許可）は 2026-12-11 改訂の Issue 本文で廃止された。表中の実測項目は外部 Gate 待ちではなく、本 Issue 自身の PoC/Benchmark・予算策定・ADR・実装・検証 Slice が解消する作業項目である。未計測の audio-rate 配送を Pass と宣言しない規則は D8 の honesty rules が引き続き担保する。

## Verification Notes

- [ ] `mise run fmt-check` Pass（`cargo fmt --all -- --check` + prek file hygiene: trailing whitespace・EOF・mixed line endings・YAML/TOML）
- [ ] 既存 control 契約（#186 `param_write`/`event`・#190 `transport_schedule`・#196 bridge・#1200 scheduled control・`AdapterCapability` 既存行・`EventList`/`Event`/`ParamValue` wire 形状）の型・doc・意味を変更していない（additive 設計のみ・非破壊）
- [ ] 未決・要実測項目が Deferred Design Concerns に全て列挙され、未計測の audio-rate 配送・`Exact`/sample-accurate 主張をしていない
- [ ] `docs/designs/README.md` index に本書の行が追加されている（既存慣行どおり active tier 末尾へ 1 行追加。全量 `index apply` の再生成は本 slice の対象外）
- [ ] Issue #318 へ、2026-11-13 Stage 1 — Deferred 記述の廃止と改訂後本文（PoC・予算策定・ADR・実装・検証を本 Issue で独立して進める）との整合を記録するコメントを投稿済み（旧コメントの「Activation Gate は別途残る」記述は改訂により失効）
