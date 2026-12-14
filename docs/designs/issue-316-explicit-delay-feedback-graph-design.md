---
id: "DESIGN-Rf316DelayFeedbackGraph01"
type: "design"
status: "draft"
lifecycle: "draft"
title: "Issue #316 Explicit Delay Feedback Graph / Bounded Scheduling — product-neutral contract design"
created: "2026-12-11"
updated: "2026-12-14"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/316"
    - "https://github.com/scarecrow173/synvelis/issues/124"
    - "https://github.com/scarecrow173/synvelis/issues/138"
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

# Issue #316 Explicit Delay Feedback Graph / Bounded Scheduling — product-neutral 契約設計

## 現行の実行範囲（#1329 / #1330、2026-12-14）

以下の初期 Slice の未決記述に対し、既定の DAG は維持。Audio は `Compiler::compile_feedback`、固定格子 Control は `ControlSchedule`、同一 spec 中の独立な両 SCC は `typed::mixed::MixedOwner` でのみ明示許可する。混在 node、domain 間配線、TimedEvent、片側の許可欠落は両側とも不採用。公開単位は 1 bank（新規 processor・履歴・固定 plan）。非 RT が準備し、入力前の `activate` で一括交換、`collect` で旧 bank を非 RT 解放。現用・受渡・返却・返却保留各 1 bank まで。未回収時は追加交換を遅延し、待機も破棄もしない。停止後に両端を非 RT で解放する。

- Control: Q=4、d=16、M=64 なら毎 tick の read→evaluate→commit が完結するため block 分の追加退避なし。遅延 1 本の履歴は d 個の f32（64 B、保持値・構造体は別）、最大 16 ticks/呼出。原点を維持する `restart_at` と tick 0 を再定義する `reset` は区別する。Linux x86_64 / EPYC 9V74 / rustc 1.99.0、`control_work_is_per_tick` release 1 回で 48,000 frames / 12,000 ticks / 経過 137.384 µs。単独の 2 node 制御系であり、複合系の所要時間ではない。
- Audio: 同環境の `feedback_cost_poc` 内 `process_feedback`（Criterion 30 標本、collect 込み）。48 kHz stereo / M=D=512、単一環・gain のみ、1/2/4/8 node の点推定 5.5641 / 5.6164 / 5.7764 / 6.2719 µs。10.667 ms 予算の約 0.052–0.059%。推奨初期上限はこの構成の計測内（1環・8 node・1 pass・1 segment、closing 信号 payload 8,192 B）。arena と多重 bank の実確保量は別。実 Plugin、最悪時間、OS スケジューリングの保証ではない。

## Context

Issue #184（M1）が確立した `ruviform-graph` の `Validator` は全 cycle を拒否する: 全 edge が `EdgeDelay::Zero` の SCC は `ZeroDelayCycle`、`EdgeDelay::Declared` を 1 本以上含む SCC は `DelayedCycleUnsupported` であり、`ValidatedGraph` は常に DAG だった。Issue #195（M2）の `ruviform-audio::typed` Compiler は DAG 上の `EdgeDelay::Declared` を `CompileError::UnsupportedEdgeDelay` で拒否し、PDC 用の `DelaySpec`/`DelayLine` ring と merge-point delay（`D_i = max(L_j) - L_i`）だけを実行意味論として持つ。`Declared` は量を持たない宣言マーカーであり、実行不能であることが M1/M2 の確定契約である。

Issue #316（RF-GRAPH-F01）は Synvelis CTL-F02 #124（Delayed Feedback Routing）・AUT-F04 #138 の将来需要に対し、「明示的 nonzero delay を含む Feedback Graph / Bounded Scheduling」の Generic Capability を Ruviform が所有することを定める。旧 POLICIES の「Consumer 需要待ち Deferred」記述は 2026-12-11 施行の新 POLICIES.md で廃止され、起票済み Issue は Consumer を待たず進める。**Issue 本文も同日に改訂され、旧 Activation Gate・Consumer 実需/実証待ち・Future/Deferred 着手制限は廃止された** — 設計 Slice に留まらず PoC・予算策定・ADR・実装・検証まで本 Issue で独立して進める（旧本文・コメント・設計文書の Activation 待ち記述は履歴であり、現行の着手条件ではない）。本書はその最初の Slice である契約設計を担う。具体 Scenario（改訂後 Issue の要件どおり RF 自身が定義する決定的 DSP/Routing Scenario）・予算数値・Offline exact vs RT の境界・採用 Scheduling 方式は、本 Issue の後続 Slice の PoC/Benchmark・ADR・実装で確定する「未決・要実測/要 Scenario」項目として Deferred Design Concerns に列挙する。

**Zero-delay cycle 拒否という現行の安全契約は本設計でも緩めない。** `Delay=0`（量子未満を含む）のみで閉じる依存 cycle は、Domain を問わず引き続き Reject である。

再利用する既存語彙（新規 Clock/Graph 正本は作らない）:

- `ruviform-graph`: `SignalDomain{Audio, TimedEvent, Control}`（`PortFormat::domain()` が唯一の正本）、`EdgeDelay{Zero, Declared}`、`Connection`/`ConnDef`、`Validator`/`ValidatedGraph`/`ValidationError`、`StableHandleMap`（Kahn + `BTreeMap` tie-break の deterministic topo）、`GraphProject`/`GraphRevision`（requested/published 区別・失敗時旧 published 維持）
- `ruviform-audio::typed`: `Compiler`/`CompiledPlan`/`PreparedPlan`/`ScheduledNode`/`InputBinding`/`EdgeBinding`、`Slot`/`SlotArena`/`DelayLine`（`delay + max_frames` ring・`process_add`）、`GraphRuntime`/`RtRuntime`/`RuntimeCommand`/`NodeEvent`/`SharedStatus`/`RuntimeFault`/`ActivationError::CommandChannelFull`（QueueFull → publish rollback）、`GraphProcessor`（`process`/`activate`/`deactivate`/`event`/`offline_support`/`io_geometry` の opt-in metadata 先例 — Issue #1241）
- `ruviform-media-core::transport_schedule`: `ClockEpochId`/`EngineFrame`/`TransportGeneration`/`PlanGeneration`/`LoopOccurrence`（epoch は frame base・plan generation と別 identity — issue-307 設計の区別を継承）
- `ruviform-media-core::timed_input`/`observe`: `ClockDomainId`/`TimestampProvenance`/`TimingObservation`（clock 文脈・観測語彙）
- `OfflineRenderSupport{Unknown, Declared, Verified}`（scoped attestation tri-state — Unknown/Declared は supported とみなさない）と Issue #198 `PreparedRender`/sequential offline driver
- RT 契約 ADR: alloc/dealloc・blocking・file/network I/O・無制限待機の RT パス禁止、API/ライフサイクル分離、`#[non_exhaustive]` 公開 enum

## Scope

### In Scope

- Domain 別 `ExplicitDelay`（量子化 delay）の IR 語彙と cycle 判定規則 — `EdgeDelay` の数量化 payload、per-domain cycle 射影、zero-total-delay cycle の Reject 維持、量子未満/未量子化 delay の扱い
- `Domain/Delay/ClockContext` ごとの Validator/Compiler **能力の明示** — default-deny の capability 語彙と、DSP Feedback / Control Modulation Loop を同一許容フラグにしない `FeedbackClass` 分離
- Feedback Gain / Clipping / Resource / RT noalloc の**型付き検証** — opt-in node contract metadata（`io_geometry`/`offline_support` 先例）と `LoopAssessment`/`FeedbackResourceBudget` の骨格
- Bounded Scheduling の**契約不変条件** — 固定順序・有界 pass・delay honesty・warm-up・決定性。具体方式は未決・要実測
- PDC/latency 会計の condensation DAG 上の扱い — feedback delay と PDC delay の分離、SCC の group latency の正直な扱い
- `GraphProject`→`GraphRuntime`/`RtRuntime` publish・Active・Retire・QueueFull・Clock Epoch・PlanGeneration への統合点の契約
- Offline exact vs RT の境界の**契約上の位置づけ**（同一 plan の sequential drive・`OfflineRenderSupport` ゲート継承）— 具体的許容差は未決
- 契約型の骨格（型シグネチャ・variant・doc 契約）の設計文書内定義。crate への実装は次 Slice

### Out of Scope

- 実装コード（`EdgeDelay` variant 追加・Validator/Compiler 変更・テスト）。本書は契約設計のみ
- 具体 Routing/DSP Scenario の確定、CPU/Buffer/Latency 予算の数値、採用 Scheduling 方式、Offline exact vs RT の許容差 — 本設計文書では確定しない。Issue #316 の後続 Slice（RF 定義の決定的 Scenario の PoC/Benchmark・予算策定・ADR・実装・検証）で確定する未決・要実測項目（Deferred Design Concerns）
- 本書以降の実装・検証 — 型付き実装・汎用 Delay/DSP/Control Test Node・独立 Oracle 検証・package 検証・Windows 動作確認は Issue #316 の後続 Slice の責務（本書は契約設計のみ。設計文書の完成は Issue の実装完了を意味しない）
- Synvelis の Track/Send/Solo Safe/FeedbackWarning/Project Policy 等の製品意味論 — crate に持ち込まない
- 既存 #184/#195 契約の破壊的変更 — additive・default-deny のみ（`EdgeDelay::Zero`/`Declared` の意味、全 cycle 拒否の default 挙動は不変）
- Control/TimedEvent domain の payload・clock・rate 契約そのもの（#186 ADR・#188・#318 の責務領域）

## Design Decisions

### D1. 契約の配置と依存方向

新規 crate は作らない。既存 DAG の境界に沿って 2 層に分ける:

| 層 | crate | 責務 |
| --- | --- | --- |
| 構造 | `ruviform-graph`（`audio-core` 依存のみ・engine/host/rt 非依存を維持） | `EdgeDelay::Explicit`/`DelayAmount`、per-domain cycle 判定、`FeedbackClass`/`FeedbackCapabilities` の語彙、`ValidationError` 系の拡張（default-deny） |
| 実行 | `ruviform-audio::typed`（`ruviform-graph` を下向き参照・既存依存方向不変） | admissible SCC の bounded schedule 化、feedback delay line の compile/run、`feedback_contract()` の収集と `LoopAssessment`、resource budget 検査 |

`ruviform-graph` は引き続き `GraphProcessor` を知らない — processor contract の解釈は engine 層の責務であり、構造層は「delay が量子を満たすか」「capability が許すか」だけを判定する。`transport_schedule` の `ClockEpochId`/`EngineFrame`/`PlanGeneration` は `ruviform-graph` に持ち込まない — clock 世代の照合は runtime/consumer 境界（`GraphRuntime`/`TransportScheduler`/plugin bridge）の既存責務であり、IR の cycle 判定は構造的事実のみを扱う。PoC で Generic Loop Scheduler/DelayNode が必要と判明した場合のみ、Issue の指示どおり実 API・テストへの分割を別途検討する。

### D2. `EdgeDelay` の数量化 — domain-native quantum

```rust
/// Builder-side / IR の edge delay。`Declared` は量を持たない
/// レガシー宣言であり、cycle 合法性の証明にも実行にも使えない
/// （現行どおり拒否対象）。
#[non_exhaustive]
pub enum EdgeDelay {
    /// ゼロ伝播遅延。
    #[default]
    Zero,
    /// 量を持たない遅延宣言（M1/M2 互換・実行 Unsupported のまま）。
    Declared,
    /// 量子化された明示遅延。単位は**受信側 port の domain** で決まる
    /// （`PortFormat::domain()` と同じ単一正本の規則）。
    Explicit(DelayAmount),
}

/// domain-native quantum の個数。`quanta >= 1` を constructor で強制し、
/// 0 以下の「明示遅延」は構築不能（ゼロは必ず `EdgeDelay::Zero`）。
/// これにより「Delay=false/0 の依存 cycle は Reject」が構造的に保たれる。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct DelayAmount {
    /// 量子個数（>= 1）。
    pub quanta: u64,
}
```

domain 別の quantum 定義（契約として固定・物理 bind の一部は未決）:

| `SignalDomain` | quantum | 根拠・未決部分 |
| --- | --- | --- |
| `Audio` | 1 sample frame（受信 port の `AudioFormat.sample_rate` 基準） | sample/frame/block のうち最小の物理基準。block 未満 delay の honor 可否は Slice 6 ADR で決定 — closing edge は `quanta >= max_frames`、forward edge は sub-block 可 |
| `Control` | 1 control scheduling quantum | control rate 契約が未確立（#186 ADR で generic Control Graph は deferred、#318 が audio-rate param を担当）。quantum の rate bind は control 契約着地後に確定 — それまでは `Unsupported` が正直な答え |
| `TimedEvent` | 1 event-stream tick | payload/時刻語彙は M3（#188 系）。`EngineFrame`/`MediaTime` 系への bind は timed-event 契約と共に確定 |

規則:

- delay の帰属は**受信側**（`ConnDef.to` の port domain）。`DomainMismatch` で edge 両端の domain は既に一致が強制されるため、from/to どちらでも値は同じ — 受信側を正本とする。
- `Explicit` は DAG edge にも置ける（delay 補償・echo send 等）。合法性は cycle 判定とは独立で、実行可否は Compiler capability が決める（DAG 上の `Explicit` は現行 `Declared` と同じく、scheduling 未対応なら defined `Unsupported`）。
- `DelayAmount.quanta` は `u64`。Compiler の `u32` frame 表現への narrowing は defined failure（`DelayOverflow` 系）であり、黙った truncate をしない。

### D3. Cycle 判定 — per-domain 射影と zero-total-delay Reject

現行の node-level SCC 判定を、**domain 別部分グラフへの射影**へ精緻化する。edge は両端 domain が一致するため、各 `SignalDomain` ごとに「その domain の edge だけを残した部分グラフ」で cycle を評価する。node-level SCC は domain を跨ぐ経路を混同し得る（例: 1 node が Audio in/out と Control in/out を持ち、Audio edge と Control edge が node 上で循環を成す場合、それは信号としては独立した 2 つの domain loop である）— 混同した判定は誤った合法化/拒否を生むため、契約上は per-domain を正本とする。

各 domain 部分グラフについて、**全 edge 種別（`Zero`/`Declared`/`Explicit`）を含むグラフで SCC を求め**、cycle を持つ各 SCC（size ≥ 2 または self-loop）を次の順で評価する:

1. SCC 内で `Explicit` edge を取り除いた残り部分グラフ（`Zero` + `Declared` のみ）が cycle を持つ場合:
   - 全 edge が `Zero` → `ZeroDelayCycle`（現行 semantics の per-domain 版。self-loop 含む）。**本設計で緩めない絶対条件。**
   - `Declared` を含む → `DelayedCycleUnsupported`（量を証明できない cycle は合法化しない — `Declared` は delay の存在宣言であって量子証明ではない）。
2. **残りが DAG でも、SCC が `Declared` edge を 1 本でも含むなら `DelayedCycleUnsupported` で拒否する。** SCC の全 edge は必ずいずれかの有向 cycle 上にあるため、`Declared` edge の存在は「`Explicit` と `Declared` が混在する cycle」の存在を意味し、その cycle の合計 delay は量子化を証明できない。手順 1 は `Explicit` を除いた残りしか検査しないため、この混在 cycle を取りこぼす — 本規則がその穴を塞ぐ。例: `A→B` が `Explicit`、`B→A` が `Declared` の 2-node cycle は、`Explicit` 除去後に cycle を持たず手順 1 を通過するが、実 cycle は `Declared` を含むため拒否。
3. `Declared` を含まず手順 1 の残りも DAG なら、SCC 内の全ての有向 cycle は少なくとも 1 本の `Explicit(>=1 quantum)` edge を含み、全 edge が `Zero` または `Explicit` で量子化済み — delay-legal な cycle（= admissible 候補 SCC）。さらに **D4 の capability** を要求し、未許可なら現行どおり拒否（`DelayedCycleUnsupported` 系の defined failure — variant 名は実装 slice で確定）。

この規則は現行より**厳密に正しい**: 現行は「SCC に Declared が 1 本でもあれば拒否」「全 Zero なら拒否」で、量子化 delay の概念がなかった。本契約は「cycle ごとの合計 delay が domain quantum で 1 以上」を判定可能にし、同時に zero-delay のみの cycle を構造的に排除し続ける。

`ValidatedGraph` の doc 契約「常に DAG」は「**明示 capability と量子化 delay が無い限り DAG**」へ精緻化される。default-deny（capability 空）では現行と bit 同一の判定結果が保たれるため、既存 `poc_ex` の ex_004 期待（`ZeroDelayCycle`/`DelayedCycleUnsupported`）は default capability で不変。`StableHandleMap` の topo は admissible SCC を含む spec では condensation DAG 上の順序 + SCC 内 deterministic 順へ拡張が必要 — 現行の「leftover を ID 順 append」fallback は暫定であり、実装 slice で正式な intra-SCC 順序を定義する（本書では要件のみ固定）。

### D4. 能力の明示 — `(SignalDomain, FeedbackClass)` の default-deny capability

「DSP Feedback と Control Modulation Loop を同一許容フラグにしない」を、capability キーの構造で保証する:

```rust
/// feedback loop の性質分類。domain とは直交する — 同じ Audio domain
/// でも DSP feedback と audio-rate modulation は別 class になり得る。
/// class の最終帰属は member node の宣言（D5）と capability 許可の
/// 双方で決まる。
#[non_exhaustive]
pub enum FeedbackClass {
    /// Audio-domain の DSP feedback（delay line・echo・resonator 等）。
    DspFeedback,
    /// Control-domain の modulation loop（LFO→parameter→…→LFO）。
    ControlModulation,
    /// TimedEvent-domain の event loop（payload 意味は M3+）。
    TimedEventLoop,
}

/// domain の canonical class 既定値 — node が class を宣言しない
/// 場合の対応付け。capability 判定は (domain, class) の組で行い、
/// canonical 既定は「まずこの class で照合する」ための写像に留まる。
///
///   Audio      → DspFeedback
///   Control    → ControlModulation
///   TimedEvent → TimedEventLoop
```

```rust
/// Validator/Compiler が構築時に受け取る feedback capability。
/// **default は全て未許可** — `Validator::validate`（現行の
/// capability 無し入口）は空 capability と同値であり、全 cycle 拒否の
/// 現行挙動を維持する。
#[non_exhaustive]
pub enum FeedbackCapability {
    /// この (domain, class) の delay-legal cycle を admissible として
    /// 受理する。実行 semantics は Compiler 側の同名 capability が別途
    /// 要求される（Validator 通過 ≠ 実行可能）。
    Permitted,
    /// 構造は受理するが node contract 未検証を許す範囲を consumer が
    /// 明示する段階（詳細は実装 slice — 本書では variant の存在のみ）。
    /// ...
}
```

capability の解決規則:

- キーは `(SignalDomain, FeedbackClass)` の直積。`Audio` domain の cycle が `ControlModulation` class を名乗ることも、capability が `(Audio, ControlModulation)` を許せば可能 — **domain と class を同一視しない**のが「同一フラグ禁止」の実装形。
- ClockContext: 現行 IR の port/edge は clock domain を持たない。capability キーへの clock context 組込みは、port への clock-domain 属性追加（additive）と共に実装 slice で確定する — 本書では「capability 解決は (domain, class, clock-context?) の順で、clock-context が未束縛の間は domain/class のみで判定し、clock 跨ぎの loop は `Unsupported`/`RequiresUserDecision`」とだけ固定する。`ClockEpochId` は loop の実行時整合に関わる実行側の照合であり、構造 validator の責務ではない（D8）。
- `Validator` は現在 `Copy` の stateless で `validate(spec)` が associated function。capability 導入は `Validator::with_capabilities(cfg)` → `validator.validate(&spec)` の method 化（または `ValidationConfig` 引数）を伴う additive 変更 — 既存呼出は default-deny のまま温存する。

### D5. 型付き安全検証 — node contract と `LoopAssessment`

 admissible SCC の安全性（gain/clipping/stability）は processor を知る engine 層で検証する。`GraphProcessor` への opt-in metadata は `io_geometry()`/`offline_support()` と同じ先例に従う:

```rust
/// `GraphProcessor` の opt-in contract（default = Unspecified —
/// admissible SCC 内での未宣言は defined failure。`io_geometry` の
/// `Unspecified` 先例と同型）。
fn feedback_contract(&self) -> FeedbackContract {
    FeedbackContract::UNSPECIFIED
}

pub struct FeedbackContract {
    /// loop の性質分類 — SCC member 間で一致が必須。
    pub class: FeedbackClass,
    /// この node が feedback path に乗せる gain の上限宣言。
    pub gain: GainBound,
    /// 発散時の clipping/non-finite 扱いの宣言（#1171 policy seam と接続）。
    pub clipping: ClippingPolicy,
    /// 安定性の正直な申告 — Unknown/Declared は supported とみなさない
    /// （`OfflineRenderSupport` tri-state と同規則）。
    pub stability: StabilityClaim,
}

#[non_exhaustive]
pub enum GainBound {
    /// 静的に証明可能な上限 |g| <= bound（有限・非負を constructor が検証）。
    Bounded { bound: f32 },
    /// parameter 変調で gain が変わる — loop 全体の worst-case を
    /// 静的に決められないため `RequiresUserDecision` 行き。
    ParameterDependent,
    /// 上限を証明できない/無制限 — reject または RequiresUserDecision。
    Unbounded,
}

#[non_exhaustive]
pub enum ClippingPolicy {
    /// clipping なし（非有限は #1171 seam の graph policy に従う）。
    None,
    /// hard clip / soft clip 等の定義済み飽和。
    Defined { kind: ClipKind },
    /// 未宣言 — admissible SCC 内では `RequiresUserDecision`。
    Undeclared,
}

#[non_exhaustive]
pub enum StabilityClaim {
    /// 測定/証明済みの安定性（scoped attestation — `Verified` と同じ
    /// 「この instance・この条件でのみ有効」の正直さ規則）。
    Verified { scope: StabilityScope },
    /// 宣言のみ・未検証 — supported とみなさない。
    Declared,
    /// 未確立。
    Unknown,
}
```

compile 時の `LoopAssessment`（per admissible SCC）:

```rust
#[non_exhaustive]
pub enum LoopAssessment {
    /// 全条件を満たす — bounded schedule で実行可能。
    Stable { report: LoopReport },
    /// 構造は合法だが安全性が静的に決まらない — consumer の明示決裁が必要。
    RequiresUserDecision { report: LoopReport, reasons: Vec<LoopDecisionReason> },
    /// capability/policy/class 不整合など実行不能 — defined failure。
    Unsupported { reason: &'static str },
    /// `FeedbackResourceBudget` 超過。
    ResourceBudgetExceeded { needed: usize, max: usize },
}
```

規則:

- admissible SCC の**全 member node** が `feedback_contract()` を宣言していること。`Unspecified` が混ざる → `RequiresUserDecision`（consumer が loop 採用を明示決裁するか、node が contract を実装するまで実行しない）。黙って loop を許可しない。
- member 間の `class` 不一致 → `Unsupported`（class 混在 loop は安全性を一意に評価できない）。
- `class` は `(domain, class)` capability で再照合 — Validator が domain canonical で通した loop でも、node 宣言 class が capability 未許可なら `Unsupported`。
- `gain` は loop 全体の合成評価が必要（複数 node の積/和）。**合成則の数値実装は未決・要実測** — 契約としては「各 node が bounded 宣言を持ち、compiler が loop 単位の worst-case bound を合成して `report` に記録する」ことだけを固定し、`ParameterDependent`/`Unbounded` は `RequiresUserDecision` へ。
- `stability` は `Verified{scope}` のみが stable 寄与。`Declared`/`Unknown` は `RequiresUserDecision` — `OfflineRenderSupport` と同じ「未検証を supported とみなさない」規則。
- `ClippingPolicy::Undeclared` は `RequiresUserDecision` — 発散時の非有限/飽和の扱いを consumer が決めない限り実行しない（#1171 nonfinite policy seam への接続点）。

### D6. Bounded Scheduling — 契約不変条件（方式は Slice 6 の ADR で決定）

feedback loop の実行は **bounded** でなければならない。契約として固定する不変条件:

1. **Delay honesty**: feedback path を通る信号は、観測される時点で宣言 `quanta` 以上前に生成されたものでなければならない。これは ring/cursor 構成で**構築的に保証**し、schedule の偶然に依存しない。consumer が「書いたばかりの値」を同一 quantum 内で読み返すことは構造的に不可能。
2. **Bounded work**: 1 callback あたりの loop 関連仕事量は plan 定数で抑える — `schedule 長 × max_loop_passes × 分割 segment 数`。収束まで反復するソルバー的実行（"repeat until stable"）は禁止。`max_loop_passes`/`max_segments` は `FeedbackResourceBudget` の一部。
3. **Deterministic order**: pass 内の node 順・edge の materialize 順は compile 時に固定（`StableHandleMap` 系の deterministic tie-break を継承）。同一 plan + 同一入力 → 同一出力。
4. **Warm-up**: plan activation 直後の feedback/delay state は宣言された初期値（既定 = silence の deterministic fill — `DelayLine::configure` の zero-fill 先例）で開始し、未初期化値を読まない。
5. **RT noalloc/no blocking**: loop 用 delay line・schedule・pass 制御は全て prepare 時確保。RT path は stamp/参照/ring の bounded copy のみ（既存 RT 契約 ADR と同規則）。

**採用方式は Slice 6 で決定済み**: `docs/adr/issue-316-feedback-bounded-scheduling.md`（ADR-20261212-rf316-feedback-bounded-scheduling）が **block 量子化** を採用した — feedback-closing edge は `quanta >= max_frames` を要求し post-producer feed の専用 ring、forward edge は任意 `quanta >= 1` で既存 delay line 機構、pass=segment=1。sub-block mode（segment 量子化）は契約拡張を前提とする将来 mode として Deferred に残る。本節は「どの方式でも満たすべき不変条件」を固定するものであり、決定の詳細・却下理由・cost model は ADR が正本。

### D7. PDC・latency 会計 — condensation DAG

- `accum` latency（`apply_pdc` の `accum[n] = own + max(parents)`）は **SCC を 1 supernode に畳んだ condensation DAG** 上で計算する。SCC 内部 edge は feedforward latency に寄与しない（loop の内部動作であり、PDC の合流整列対象ではない）。
- **feedback delay ≠ PDC delay**: feedback edge の `Explicit` delay は loop の信号遅延であり、merge-point の位相補償（PDC）ではない。両者を同一 `DelaySpec`/`total_latency` に混算しない — feedback delay line は PDC ring とは別 class の bounded state として compile する（実装詳細は slice、契約上の分離はここで固定）。
- **SCC の group latency は静的に導出不能**: loop の位相応答は gain/frequency 依存であり、DAG の `max-accum` 式は適用できない。契約: SCC の latency 寄与は `LoopReport` に `latency: LoopLatency` として記録し、`LoopLatency::{Undetermined, Declared{frames}}` とする — consumer が宣言した値のみ PDC/`total_latency` に使え、`Undetermined` を 0 や推定値で埋めない（`LatencyStatus::Unsupported` の「黙って 0 を仮定しない」先例）。
- `total_latency` は condensation DAG 上の max accum + 各通過 SCC の declared latency で計算し、`max_delay_frames` 超過は既存 `DelayOverflow` 系の defined failure。feedback delay 自体の総量（quanta×rate 換算）も `FeedbackResourceBudget` で別途 bound する。

### D8. Runtime / Publish / Epoch 統合

既存 `GraphRuntime`/`RtRuntime` の機構をそのまま使う — 新しい RT 公開/swap 機構を作らない:

- **Publish/Active/Retire**: `Compiler` が admissible plan（schedule + feedback delay line specs + `LoopReport`）を `CompiledPlan` 化 → `GraphRuntime::publish` が `RuntimeCommand` を `try_push`（full → `ActivationError::CommandChannelFull` で publish 中止 = last-good rollback）→ snapshot publish。generation 照合・stale discard・`SharedStatus`/`RuntimeFault` の枠組みは不変。
- **QueueFull/Overflow**: command channel・event channel・retire channel の full は全て既存の defined failure/counter であり、feedback 追加で新しい失敗経路を作らない。`RuntimeFault` への新 variant（例: feedback state fault）は `#[non_exhaustive]` enum への additive 追加として実装 slice で行う。
- **Clock Epoch / PlanGeneration**: feedback/delay state は `ClockEpochId` と `PlanGeneration` に紐付く。epoch 断絶（device restart・clock jump・`DeviceError::ClockDiscontinuity` 系）は loop state を跨がない — 既定は warm-up reset（silence）+ status 記録。carry-over を許すかは consumer 宣言事項（本書では「跨がない」が既定契約）。plan generation 変更時の ring 内容の扱いも同規則（deterministic warm-up が既定、carry-over は明示 opt-in — 詳細は slice）。
- **Offline 境界**: 同一 `PreparedPlan` を #198 sequential driver が駆動する構造は不変。SCC member の `OfflineRenderSupport::Verified` scoped attestation が Exact Render の前提（`Unknown`/`Declared` は拒否 — 既存 preflight 規則を SCC にも適用）。**Offline が RT と同一 scheduling quantum を使うか、より細かい quantum で high-precision render し許容差を consumer が検証するかは未決・要実測** — 契約上は「offline/RT で delay honesty と bounded work の不変条件は共通、bit-exact 同一性は `Verified` attestation の scope でのみ主張する」と固定する。

### D9. 既存契約との関係（非破壊）

- `EdgeDelay::Zero`/`Declared` の意味・`ConnDef` 既存 field・`Validator::validate` の default 呼出・`ValidatedGraph` の DAG 保証（default-deny 下）・ex_001〜ex_006 の期待は全て不変。`Explicit`/`DelayAmount`/`FeedbackClass`/`FeedbackCapabilities`/`FeedbackContract`/`LoopAssessment` は全て additive。
- `GraphProcessor` への `feedback_contract()` は default `Unspecified` を返す opt-in — `io_geometry()`（#1241）・`offline_support()`（#198）と同じ「既存 implementor を壊さない metadata hook」先例。
- `poc_ex` の `DelayedCycleUnsupported`/`ZeroDelayCycle` 期待は default capability で維持。capability 付き validator の新規 case は実装 slice の test-spec で扱う。
- `PortFormat::Control`/`TimedEvent` は marker のまま — payload/rate/clock の契約は本 Issue の範囲外（#186/#188/#318）。本設計は delay の**構造的語彙**だけを先に固定し、payload 未確定 domain の loop は capability `Unsupported` が正直な現状答えであることを明記する。
- `ruviform-graph` の依存（`audio-core` のみ）・`ruviform-audio` → `ruviform-graph` の依存方向・TA-003 の構造証明を維持。`transport_schedule` 語彙は engine/consumer 側で参照し、graph 層に逆流させない。

### D10. 不変条件（honesty rules）

1. **zero-total-delay / 未量子化 cycle は Domain を問わず Reject** — cycle 上の全 edge の delay 属性を走査し、`Declared` edge を 1 本でも含む cycle（`Explicit` との混在 cycle を含む）、または `Explicit(>=1)` を 1 本も持たない cycle（`Zero` のみで閉じる cycle）は拒否。`DelayAmount::new(0)` は構築不能。
2. **Silent feedback 禁止** — admissible cycle は capability 設定 + node contract 宣言 + `LoopAssessment` を全て要求する。default-deny で現行挙動不変。
3. **DSP Feedback ≠ Control Modulation** — `(domain, class)` の組で独立に許可/拒否し、単一の「feedback allowed」フラグを作らない。
4. **Bounded scheduling のみ** — 収束反復・data-dependent 反復・無制限 pass を禁止。per-callback 仕事量は plan 定数で抑える。
5. **正直な outcome** — `Unsupported`/`RequiresUserDecision`/`ResourceBudgetExceeded`/`LoopLatency::Undetermined` は typed であり、`Ok(0)`・推定値・黙った許可で埋めない。未計測の安定性を `Stable` と主張しない。
6. **製品意味論の非流入** — Synvelis の Solo Safe/Send Mute-follow/FeedbackWarning/Project Policy/UX を crate に持ち込まない。本契約は generic な delay/cycle/safety のみ。
7. **PDC ≠ feedback delay** — 位相補償と loop 信号遅延を別機構として扱い、`total_latency`/`DelaySpec` で混算しない。
8. **測定依存項目を契約で断定しない** — 本書は契約設計のみ。Scenario・予算・Scheduling 方式・Offline 境界は「未決・要実測/要 Scenario」として Deferred に隔離し、Issue #316 の後続 Slice（PoC/Benchmark・ADR・実装・検証）で確定する。旧 Activation Gate は 2026-12-11 改訂で廃止されており、外部の着手条件としては存在しない。

## Data Flow

- **非 RT（構築・検証）**: consumer が `GraphBuilder` で `ConnDef{delay: EdgeDelay::Explicit(DelayAmount{quanta})}` を宣言 → `Validator::with_capabilities(cfg).validate(&spec)` が per-domain cycle を評価 → delay-legal かつ capability 許可の SCC のみ admissible（それ以外は `ZeroDelayCycle`/`DelayedCycleUnsupported` 系で拒否）→ `ValidatedGraph`（DAG 部分は従来 topo、SCC は condensation + deterministic intra-SCC 順）。
- **非 RT（compile・評価）**: `Compiler` が admissible SCC ごとに member の `feedback_contract()` を収集 → `class` 一致・`(domain,class)` capability 再照合・`gain`/`clipping`/`stability` 合成 → `LoopAssessment` → `Stable` なら bounded schedule（固定順序・有界 pass）+ feedback delay line specs + `LoopReport`（delay quanta・gain bound・latency 宣言）を `CompiledPlan` に格納。`RequiresUserDecision`/`Unsupported`/`ResourceBudgetExceeded` は defined failure で publish しない。
- **非 RT（publish）**: `GraphRuntime::publish` → command `try_push`（full → `CommandChannelFull` rollback）→ snapshot publish → generation++。
- **RT**: `RtRuntime::process` が plan generation 照合 → install/remove/event drain → schedule 順に feedforward edge は既存 materialize（map + PDC delay line）、feedback edge は feedback delay line（ring）経由で履歴を読み scratch/slot へ → `GraphProcessor::process` → output stamp。SCC 内は pass 境界で ring write/read cursor を進め、delay honesty を構築的に維持。alloc/block/I/O なし。
- **非 RT（観測）**: `LoopReport`/`LoopAssessment`/`SharedStatus`/`RuntimeFault`/`retire_overflows` で loop の健全性・fault を観測。`OfflineRenderSupport::Verified` scoped attestation が offline Exact Render の前提。

## Non-Functional Constraints

- additive のみ（既存 variant/型/呼出の意味を変えない）。`unsafe` 不使用。公開 enum は `#[non_exhaustive]`。crate-local error enum 規約（`ValidationError`/`CompileError`/`PrepareError`/`ActivationError` 系に新 variant を追加する形）。`**RT contract:**` doc ラベルを API 単位で付与。
- 決定性: SCC 検出・cycle 判定・schedule 順・pass 順・ID/slot 採番は `BTreeMap`/`BTreeSet` と deterministic tie-break のみ。同一 spec + 同一 capability → 同一判定結果。
- 依存方向維持: `ruviform-graph` は `audio-core` のみ、`ruviform-audio` → `ruviform-graph` 下向き、`transport_schedule` 語彙は上位層でのみ参照。
- 文書のみの変更 — `mise run fmt-check`（prek file hygiene: trailing whitespace・EOF・mixed line endings・YAML/TOML）を Pass させる。Rust test は対象外（POLICIES §5: 文書のみの変更は軽量チェックのみ）。

## Risks and Trade-offs

- **契約が実測なしに複雑化するリスク**: 骨格型と不変条件のみを定義し、方式・数値・Scenario は全て Deferred 表に「未決・要実測/要 Scenario」として隔離。実装 slice で測定後に ADR で確定する。
- **per-domain cycle 射影の実装複雑さ**: node-level SCC から domain 別部分グラフへの射影は Tarjan の適用単位を変えるだけだが、domain 混在 node の扱いを誤ると誤判定になる — 契約で per-domain を正本と明記し、実装 slice の test-spec で混在 fixture を必須とする。
- **`Declared` のレガシー意味との混同**: `Declared`（量なし）と `Explicit`（量子化済み）を併存させると caller が誤用し得る — doc で「`Declared` は cycle 証明・実行の両方に使えない」ことを明記し、実装時に deprecation 経路を検討する。
- **gain bound の表現力不足**: per-node `GainBound` の loop 合成則は未決。`ParameterDependent` を `RequiresUserDecision` に倒す設計は安全側だが、実用上ほぼ全ての modulated feedback が decision 行きになる可能性 — 実測で許容範囲を確認するまでの正直な保守解。
- **SCC の `ValidatedGraph` 不変条件緩和**: 「常に DAG」の doc 契約を capability 条件付きへ精緻化するが、default-deny で現行保証は不変。`StableHandleMap` の intra-SCC 順序は暫定 fallback のまま — 実装 slice で正式化が必要。
- **feedback state の plan swap/epoch 挙動**: warm-up reset 既定は安全だが、carry-over を許す consumer 要件が出た場合の契約が未設計 — 現時点では opt-in 宣言の余地のみ残し、詳細は slice。

## Deferred Design Concerns

| 論点 | 本設計での扱い | 移管先 / 解除条件 | リスク |
| --- | --- | --- | --- |
| 具体 Routing/DSP Scenario と既存 Graph の表現不能 Gap | **Slice 1 で確定** — Scenario FB-A〜FB-E・Gap 分析・契約骨格の実装は本書末尾「Slice 1 実施記録」に記録。loop 構成・必要 delay 粒度・表現不能点の実証は `feedback_ex.rs`/`typed_compiler.rs` の PoC で検証済み | Issue #316 後続 Slice（Scheduling 方式は Slice 6 ADR で決定済み — 残るは予算数値・実行意味論・検証） | 想定外の loop 形状（多重 loop・domain 混在・極小 delay）が契約の想定外に落ちる |
| CPU/Buffer/Latency 予算の数値 | **枠組みは Slice 1 で定義・`FeedbackResourceBudget` 型は Slice 2・評価器の budget 検査は Slice 3 で実装済み（数値は `new` で明示指定・`Default` なし）・Slice 5 で callback/ring/merge/validate/assess の単価を実測済み（`evidence/rf316/feedback_cost_poc-bench-2026-12-12.txt`）・Slice 6 で block mode の CPU モデルを closed-form 化（pass=segment=1・係数は Slice 5 実測値）・数値は未決・要実測** — 項目は「Slice 1 実施記録 > 予算枠組み」と「Slice 2/3/5/6 実施記録・ADR D4」に列挙。具体値は Scenario の budget 実測後 | Issue #316 後続 Slice（PoC/Benchmark による予算策定 → 数値確定） | budget が実測と乖離し `ResourceBudgetExceeded` 多発または過小設計 |
| 採用 Scheduling 方式 | **Slice 6 で決定** — `docs/adr/issue-316-feedback-bounded-scheduling.md`（ADR-20261212-rf316-feedback-bounded-scheduling、accepted）が **block 量子化** を採用: closing edge（schedule 位置で `pos(from) >= pos(to)`、self-loop 含む）は `quanta >= max_frames` を要求し post-producer feed の専用 ring、forward edge は任意 `quanta >= 1` で既存 delay line 機構。pass=segment=1。sub-block mode（segment 量子化）は segment-safe processor 契約・sub-block I/O window・overhead 実測を前提とする将来 mode として Deferred（棄却ではない） | 決定済み（ADR）。sub-block mode は Scenario が sub-block delay を要求した時点で独立 Slice | 選択を誤ると delay honesty か bounded work のどちらかを犠牲にする — block mode は D6-1〜5 を構築的に満たすことを ADR で検証済み |
| Audio feedback の最小 delay 粒度（1 sample vs block 整列） | **Slice 6 で決定** — v1 は **block 整列**（closing edge の min delay = `max_frames`、512 frames/48 kHz で約 10.7ms）。forward edge（DAG edge・region 内 forward `Explicit`・inter-region）は sample 精度の delay をそのまま honor 可能。sub-block の closing delay は `LoopAssessment::Unsupported`（defined failure — 型追加不要）— assessor 側の gate は Slice 7 で実装済み（compile 側は execution path 開放 Slice で同一規則を適用） | 決定済み（ADR D2/D3）。sub-block closing delay は O2 mode の着地待ち | sub-block を要求する Scenario で O2 の契約拡張が先行条件になる — Consumer 需要確定まで着手しない |
| Offline exact vs RT の境界 | **未決・要実測** — 同一 quantum の bit-exact か、offline 高精度 + consumer 検証の許容差か | Issue #316 後続 Slice（`OfflineRenderSupport::Verified` scope の実測 → ADR） | offline/RT で結果が乖離し Exact Render の `Verified` が付かない |
| Control/TimedEvent domain の delay quantum の物理基準 | **未決・要契約** — control rate・event payload/時刻語彙が未確立（#186/#188/#318）。Slice 3 の評価器は非 Audio SCC を quantum→frame 結合不能として `Unsupported` に固定済み | Issue #316 後続 Slice + 各 domain 契約の着地 | `Unsupported` が長期既定になり domain 間の非対称が固定化 |
| ClockContext の IR/edge 紐付け | 骨格のみ — capability キーへの clock-context 組込みは port/edge への clock-domain 属性追加（additive）と共に確定 | Issue #316 後続 Slice（port clock-domain 属性の additive 設計） | clock 跨ぎ loop が domain/class だけでは判別不能なまま残る |
| Loop の group latency の扱い | 型は Slice 2・評価器は Slice 3 で実装済み — `LoopReport.latency` は宣言 channel が無いため常に `Undetermined`。合成・測定方法は未決 | Issue #316 後続 Slice（実装 + 実測） | PDC が `Undetermined` だらけになり consumer が declared latency を乱用 |
| Feedback gain bound の loop 合成則 | 型は Slice 2・暫定 product 合成は Slice 3 で実装済み（`Unbounded`/`Unspecified`→`Unbounded`、`ParameterDependent`→`ParameterDependent` の tri-state 保存。積の `f32` overflow は `GainCompositionOverflow` で `RequiresUserDecision`、`Stable` にしない）— 正式な合成式は未決・要実測 | Issue #316 後続 Slice（実装 + 実測） | `ParameterDependent` の多用で実用 loop が全て decision 待ちになる |
| Plan swap/epoch 時の feedback state carry-over | 既定 = deterministic warm-up reset（silence）を固定、carry-over opt-in の詳細は未決 | Issue #316 後続 Slice（carry-over 要件の判定 + 実装） | carry-over 要件が出たとき契約不足で再設計 |
| 設計文書以降の実装・検証 Slice | **Slice 1 で IR 契約骨格、Slice 2 で node contract 型骨格、Slice 3 で `LoopAssessment` 評価器、Slice 4 で condensation DAG schedule 正式化（`ScheduleRegion`/`regions()`）、Slice 5 で feedback cost model 実測 PoC（`feedback_cost_poc` module + criterion bench + evidence）、Slice 6 で bounded scheduling 方式決定 ADR（`docs/adr/issue-316-feedback-bounded-scheduling.md` — block 量子化採用・sub-block は Deferred mode）、Slice 7 で scheduling-quantum gate（`EdgeScheduleClass`/`edge_schedule_class` + `LoopAssessor` region-scope 適用）、Slice 8 で feedback ring 契約（`FeedbackRingSpec`/`FeedbackRingSpec::closing`/`FeedbackPlan`）・`PreparedPlan::feedback` 格納・`LoopAssessor` の region-scope delay 会計まで実装済み**（各実施記録参照）。Issue #316 は 2026-12-11 改訂により外部 Activation Gate なしで独立して進める。残りは feedback delay line の RT 実行意味論と `FeedbackPlan` 充填（execution path 開放は capability gate 設計確定まで禁止）・compile 統合・Test Node・独立 Oracle 検証・package 検証・Windows 動作確認・Close | Issue #316 後続 Slice（ADR の決定に従い実装 → 検証） | 設計文書や契約骨格の完成を Issue 完了と誤認しないこと |

## Slice 1 実施記録（2026-12-11 — 契約骨格 + Scenario/Gap/予算枠組み）

Issue #316 改訂本文の最初の実装 Slice（本書が「次 Slice」とした範囲のうち、契約骨格・Scenario/Gap・予算枠組みまで）。D1–D10 の契約を実コードへ落とした内容・確定した Scenario・Gap 分析・予算枠組み・次 Slice への引き継ぎを記録する。数値・方式の未決項目は引き続き Deferred Design Concerns が正本であり、本節は実測値を主張しない。

### 実装した契約骨格（additive のみ）

- `ruviform-graph`:
  - `DelayAmount { quanta: u64 }` — `DelayAmount::new(quanta)` は `0` で `None`（zero explicit delay は構築不能）。`EdgeDelay::Explicit(DelayAmount)` variant を追加。
  - `FeedbackClass { DspFeedback, ControlModulation, TimedEventLoop }` と `canonical_feedback_class(domain)` — IR node は class を宣言しないため、domain→class の canonical 写像のみを validator が使う。
  - `FeedbackCapabilities` — 許可 `(SignalDomain, FeedbackClass)` の `BTreeSet`。`new()` は空 = default-deny。
  - `FeedbackValidator`（`Validator::with_capabilities(caps)` / `FeedbackValidator::new(caps)`）— 非 cycle 規則は `Validator` と同一 pipeline。cycle 判定のみ per-domain SCC 射影: domain 内部分グラフで Tarjan SCC → SCC ごとに (1) `Explicit` を除いた remainder が acyclic であること（= 全 directed cycle が ≥1 `Explicit` を持つ、D3/D10-1）、(2) remainder cycle は `ZeroDelayCycle`/`DelayedCycleUnsupported`、`Declared` を含む混在 cycle も `DelayedCycleUnsupported`、(3) delay-legal な SCC は `(domain, canonical class)` が capabilities に無ければ `FeedbackNotPermitted`。
  - `ValidationError::FeedbackNotPermitted { nodes, domain, class }` を追加。
  - `Validator::validate`（legacy path）は不変 — `Explicit` を含む cycle も `DelayedCycleUnsupported` で拒否し、`ValidatedGraph` は常に DAG。
- `ruviform-audio::typed`:
  - `Compiler::compile` 冒頭で全 `Connection` の `delay != EdgeDelay::Zero` を走査し `CompileError::UnsupportedEdgeDelay` — `FeedbackValidator` が admissible と判定した cyclic `ValidatedGraph` も defined failure で止まり、schedule 不整合に到達しない（bounded scheduling 未実装のため）。`bind_ports` 側の `Declared` 限定チェックも `!= Zero` に一般化。

### Scenario 定義（RF 決定的 — Test DSP/Routing）

| ID | 構成 | 必要な delay | 検証対象 |
| --- | --- | --- | --- |
| FB-A | Audio Processor×2 の feedback pair（`a.out→b.in` Zero、`b.out→a.in` Explicit(N)）— echo/resonator 相当の Test DSP loop | ≥1 sample frame（sub-block 要求の有無は方式依存・未決） | per-domain 判定・capability gate・delay honesty |
| FB-B | 3 node loop（`a→b→c→a`）で `Explicit` edge が一部のみ — 「全 directed cycle が ≥1 Explicit」を満たすかの判定 | ≥1 quantum/edge | remainder-SCC 判定（zero sub-cycle 混在の負例は `fb_009`） |
| FB-C | Control domain の modulation loop（Control port 同士の cycle） | quantum 基準未決（control rate 契約は #186/#188/#318） | `(Control, ControlModulation)` が `(Audio, DspFeedback)` と独立に gate されること（`fb_007`） |
| FB-D | Audio feedback pair + Control loop を同一 spec に同居 | — | domain 別 SCC 射影が互いに干渉しないこと |
| FB-E（負例） | all-Zero cycle / `Declared` 混在 cycle / Explicit+Declared 混在 cycle | — | honesty rules: `ZeroDelayCycle`/`DelayedCycleUnsupported`（`fb_008`–`fb_011`） |

PoC: `crates/ruviform-graph/tests/feedback_ex.rs`（fb_001–fb_011）と `crates/ruviform-audio/tests/typed_compiler.rs` の `g2_02_explicit_edge_delay_rejected` / `g2_02_feedback_validator_admitted_cycle_rejected` が本 Scenario の executable 証拠。CPU/Buffer/Plugin latency/Offline exact/RT の予算項目は次節の枠組みに従う。

### Gap 分析（既存 #184/#195 契約の表現不能点）

1. **量の無い delay**: `EdgeDelay::{Zero,Declared}` では「N quantum の delay」を表現不能 → `DelayAmount`/`Explicit` で解決（本 Slice）。
2. **cycle 判定が node-level 一括**: domain 混在 graph で「Audio loop は合法・Control loop は拒否」を表現不能 → per-domain SCC 射影 + capability で解決（本 Slice）。
3. **capability 語彙が無い**: feedback 許容を単一 flag にすると DSP/Control を分離できない → `(domain,class)` default-deny で解決（本 Slice）。
4. **`ValidatedGraph` の DAG 保証と `StableHandleMap`**: admissible SCC を持つ spec では topo order が schedule にならない → doc を精緻化し、cyclic leftover は ID 順 append（deterministic・非 schedule）と明記。**condensation DAG 上の正式順序は次 Slice**。
5. **実行意味論が無い**: delay line・bounded pass・`LoopReport` 未実装 → compiler は defined rejection で止める（本 Slice）。実装は次 Slice 以降。

### 予算枠組み（`FeedbackResourceBudget` — 数値は未決・要実測）

compile 時に admissible SCC ごとに計測・固定する項目の枠組み（D5/D6 の契約に従う）:

- **CPU**: `max_loop_passes × |SCC member| × per-node process cost` + feedforward cost が `max_frames` quantum あたりの budget 内に収まること。pass 数・segment 数は plan 定数であり、収束反復は禁止（D6-2）。
- **Buffer**: feedback delay line ring ≥ `quanta + max_frames`。既存 `DelayLine`/`max_delay_frames`/`max_delay_lines` の枠組みを再利用するか別 class にするかは次 Slice の ADR。SCC merge point の scratch slot も同予算。
- **Plugin latency**: node `latency()` は loop period に加算されるが feedback quantum とは別会計（D7: PDC ≠ feedback delay）。`LoopLatency` への畳み込みは consumer `Declared{frames}` のみ。
- **Offline exact vs RT**: 同一 plan の sequential drive・`OfflineRenderSupport::Verified` scope は D8 の契約どおり。sub-block quantum の bit-exact 性・許容差は未決・要実測。
- **RT**: alloc/blocking/IO 禁止・publish は既存 `GraphRuntime` command channel のみ。feedback 追加で新しい RT 失敗経路を作らない（D8）。

### 次 Slice への引き継ぎ（残件）

- `FeedbackContract`/`GainBound`/`ClippingPolicy`/`StabilityClaim`/`LoopAssessment`/`LoopReport`/`LoopLatency`/`FeedbackResourceBudget` の型実装 + `GraphProcessor::feedback_contract()` opt-in hook。
- Bounded scheduling 方式の選定（block 量子化 / span 細分化 / sub-block / multi-pass）→ 実測 → ADR。
- feedback edge の実行意味論（ring delay line・pass 内 cursor 規則）と `CompiledPlan`/`LoopReport` への格納。
- `StableHandleMap`/compile schedule の condensation DAG 正式化。
- gain bound 合成則・`LoopLatency` 合成・epoch/plan-swap carry-over 既定の実装。
- Offline exact vs RT 境界の実測と `Verified` scope 確定。

## Slice 2 実施記録（2026-12-11 — node contract 型骨格 + `feedback_contract` hook）

Issue #316 改訂本文の次 Slice（Issue コメント「次 Slice（残件）」の先頭項目）。D5–D8 の契約語彙を `ruviform-audio::typed` へ additive に実装した。評価ロジック（contract 収集・class 一致・gain 合成・budget 検査・bounded scheduling）は未実装であり、本 Slice の型は全て inert metadata — compile 経路と安全契約は不変。

### 実装した契約骨格（additive のみ）

- `crates/ruviform-audio/src/typed/feedback.rs`（新規）+ `typed/mod.rs` 再 export:
  - `FeedbackContract` — `io_geometry` の `Unspecified` 先例と同型の opt-in enum（`Unspecified` / `Declared { class, gain, clipping, stability }`）。設計スケッチの struct + `UNSPECIFIED` は struct では Unspecified を表現できないため enum で解決し、D5 の「`io_geometry` の `Unspecified` 先例と同型」を優先した。`FeedbackContract::UNSPECIFIED` const も提供。
  - `GainBound` — `Bounded { bound: f32 }` / `ParameterDependent` / `Unbounded`。`Bounded` variant は variant-level `#[non_exhaustive]` で crate 外の literal 構築を禁止し、`GainBound::bounded(f32) -> Option<Self>` のみが有限・非負を検証して構築する（D5「constructor が検証」を構造的に強制）。
  - `ClippingPolicy` — `None` / `Defined { kind: ClipKind }` / `Undeclared`。`ClipKind::{Hard, Soft}` は #1171 nonfinite policy seam への接続点。閾値・カーブ等のパラメータは processor 内部に属し契約外。
  - `StabilityClaim` — `Verified { scope: StabilityScope }` / `Declared` / `Unknown`（`OfflineRenderSupport` tri-state と同じ「未検証を supported とみなさない」規則）。`StabilityScope { id: u64 }` は opaque — compiler は記録・比較するが内容を解釈しない。
  - `LoopLatency` — `Undetermined` / `Declared { frames: u32 }`（D7: consumer 宣言値のみ PDC/`total_latency` に使用可。`Undetermined` を 0・推定値で埋めない）。
  - `LoopReport` — `members`/`domain`/`class`/`min_explicit_quanta`（SCC 内 `Explicit` edge の最小 quantum — 全 directed cycle の合計 delay の保守的下界、domain quanta）/`gain`/`latency`。
  - `LoopDecisionReason` — `ContractUnspecified`/`GainParameterDependent`/`GainUnbounded`/`StabilityUnverified`/`ClippingUndeclared`（各 `node: NodeId` 付き）。
  - `LoopAssessment` — `Stable{report}`/`RequiresUserDecision{report,reasons}`/`Unsupported{reason}`/`ResourceBudgetExceeded{needed,max}`。
  - `FeedbackResourceBudget` — `max_loop_passes`/`max_segments`/`max_loops`/`max_edge_delay_frames`/`max_total_delay_frames`。`Default` は意図的に無し（未実測の既定値を暗黙に選ばせない。`max_edge_delay_frames`/`max_total_delay_frames` は PDC の `CompilerConfig::max_delay_frames` とは別会計 — D7）。
- `GraphProcessor::feedback_contract()` — default `FeedbackContract::UNSPECIFIED` を返す opt-in hook（`io_geometry()`/`offline_support()` と同じ非破壊 metadata 先例）。既存 implementor（`PluginNode`/`TerminalNonFiniteProcessor`/test `GainNode` 等）は default を継承し、宣言なし = `RequiresUserDecision` 行きの正直な既定。
- 安全契約: compile 経路は不変 — `Compiler` は引き続き全 non-zero `EdgeDelay` を upfront `UnsupportedEdgeDelay` で拒否し、FeedbackValidator-admitted cyclic spec が実行に進む経路は新設していない（D9・honesty rules 維持）。

### 次 Slice への引き継ぎ（残件）

- `LoopAssessment` 評価の実装（admissible SCC 検出 → member contract 収集 → class 一致・`(domain,class)` capability 再照合 → gain 合成 → `FeedbackResourceBudget` 検査）。`ValidatedGraph`/`StableHandleMap` の condensation DAG 正式化が前提。
- bounded scheduling 方式の実測 → ADR、feedback delay line 実行意味論（ring・pass 内 cursor・delay honesty）、`CompiledPlan`/`LoopReport` への格納。
- gain bound 合成則・`LoopLatency` 合成・epoch/plan-swap carry-over 既定、`FeedbackResourceBudget` 数値の PoC/Benchmark 策定、Offline exact vs RT 境界の実測と `Verified` scope 確定。

## Slice 3 実施記録（2026-12-11 — `LoopAssessment` 評価）

Issue #316 改訂本文の次 Slice（Slice 2 引き継ぎ先頭項目）。`FeedbackValidator` が admissible と判定した explicit-delay cyclic spec に対し、SCC ごとの contract 収集・class/capability 再検査・gain 合成・`FeedbackResourceBudget` 検査を行い `LoopReport`/`LoopAssessment` を返す純粋な解析器 `LoopAssessor` を additive に実装した。評価は compile/runtime から呼ばれない opt-in API であり、compile path の `UnsupportedEdgeDelay` 拒否は不変 — 実行経路は依然として開かない。

### 実装した評価器（additive のみ）

- `crates/ruviform-graph`:
  - `FeedbackScc { members, domain, min_explicit_quanta }` — `FeedbackValidator` が capability admission した SCC を `ValidatedGraph` へ記録する構造データ。`members` は昇順 `NodeId`、`min_explicit_quanta` は SCC 内 `Explicit` edge の最小 quantum（全 directed cycle 合計 delay の保守的下界）。
  - `ValidatedGraph::feedback_sccs()` — deterministic な domain-then-discovery 順の記録列。legacy `Validator`（常に DAG）と acyclic spec では空。
- `crates/ruviform-audio/src/typed/feedback.rs` + `typed/mod.rs` 再 export:
  - `LoopAssessmentOutcome` — plan レベル budget 超過（`max_loops`/`max_total_delay_frames`）は `ResourceBudgetExceeded{needed,max}` の単一 defined failure、そうでなければ SCC ごとの `Assessed{assessments}`（`feedback_sccs()` と同順）。
  - `LoopAssessor::new(capabilities, budget, max_frames)` / `assess(graph, contract_of)` — `contract_of: impl Fn(NodeId) -> FeedbackContract` で member contract を収集（`GraphProcessor::feedback_contract()` を引く lookup を caller が渡す形。boundary/未宣言は `UNSPECIFIED`）。

### 判定規則（SCC ごと、固定 precedence）

1. **非 `Audio` domain** → `Unsupported`（Control/TimedEvent の quantum→frame 結合は Deferred のまま — D2。誤った換算をしない）。
2. **member class 不一致** → `Unsupported`（混在 class の loop を一つの safety domain として評価しない — D5）。
3. **declared `(domain,class)` の capability 再検査** → 未許可なら `Unsupported`。validation は canonical pair で admit するため、node 宣言 class が canonical と異なる場合は宣言 pair 自身の許可が必要。
4. **gain 合成（暫定）** — 全 member `Bounded` なら積を合成（`f64` 中間、非有限・`f32` 超過は `Unbounded` へ collapse — 測定 Slice までの provisional 規則）。`Unbounded`/`Unspecified` member があれば `Unbounded`、`ParameterDependent` のみなら `ParameterDependent`。個別 bound が全て有限でも積が `f32` 範囲を overflow した場合は合成 gain が `Unbounded` となり、`LoopDecisionReason::GainCompositionOverflow`（node を持たない合成レベルの reason）で `RequiresUserDecision` — `Stable` にしない。
5. **per-loop delay budget** — SCC 内 `Explicit` edge ごとに `quanta + max_frames` の ring を保守的に計上し、最大単一 line が `max_edge_delay_frames` 超過なら `ResourceBudgetExceeded`。
6. **verdict** — reason が空なら `Stable{report}`、さもなくば `RequiresUserDecision{report,reasons}`。`Unspecified`/`Declared`/`Unknown` stability・`ParameterDependent`/`Unbounded` gain・`ClippingUndeclared` は全て reason へ記録され、未検証を Pass に見せない。`LoopReport.latency` は宣言 channel が無いため常に `Undetermined`（D7）。

plan レベルでは `max_loops`（SCC 数）と `max_total_delay_frames`（Audio domain の `Explicit` edge ごとの `quanta + max_frames` 総和 — 非 Audio は frame 換算不能のため計上しない）を per-loop 判定より先に検査する。`max_loop_passes`/`max_segments` は bounded scheduling 実装まで意味を持たない計画定数であり、本 Slice の評価器は消費しない。

### 安全契約（honesty rules 維持）

- 評価器は `ValidatedGraph` を読むだけで spec・mapping・compile 経路を変更しない。`Compiler` は引き続き全 non-zero `EdgeDelay` を upfront `UnsupportedEdgeDelay` で拒否し、`FeedbackValidator`-admitted cyclic spec が実行に進む経路は新設していない（テスト `assess_does_not_open_the_execution_path` が同一 spec の Stable 評価と compile 拒否を併記して固定）。
- `StableHandleMap` の condensation DAG 正式化は実行 slice の前提として Deferred のまま — 評価は schedule を必要とせず記録済み SCC のみを消費する。

### 次 Slice への引き継ぎ（残件）

- condensation DAG 上の正式 intra-SCC 順序（`StableHandleMap` 暫定 fallback の置換）。
- bounded scheduling 方式の実測 → ADR、feedback delay line 実行意味論（ring・pass 内 cursor・delay honesty）、`CompiledPlan`/`LoopReport` への格納、`LoopAssessor` の compile 統合判断。
- gain 合成則の実測確定（現行は暫定 product）、`LoopLatency` 合成・宣言 channel、`FeedbackResourceBudget` 数値の PoC/Benchmark 策定、`max_loop_passes`/`max_segments` の消費側実装、epoch/plan-swap carry-over 既定、Offline exact vs RT 境界の実測と `Verified` scope 確定。

## Slice 4 実施記録（2026-12-12 — condensation DAG schedule 正式化）

Issue #316 改訂本文の次 Slice（Slice 3 引き継ぎ先頭項目「condensation DAG 上の正式 intra-SCC 順序」）。`StableHandleMap` の暫定 fallback（cyclic leftover を ID 順 append）を、node-level SCC の condensation DAG 上の正式な schedule order へ置き換えた。additive のみ — DAG spec の順序は bit 同一で、compile/runtime 経路は不変（`UnsupportedEdgeDelay` は引き続き全 non-zero edge を拒否）。

### 実装した schedule order（`ruviform-graph`）

- `StableHandleMap::new` は `schedule_order(spec)` を呼び、(1) **node-level SCC**（全 edge 種別・全 domain を含む到達可能性 — node の `process` が全 domain の port を同時に扱うため、schedule の不可分単位は node）を Tarjan で求め、(2) SCC を代表 `NodeId`（最小 member）昇順に整列して condensation DAG を構成し、(3) region 間 edge で Kahn topo（ready は region index 昇順 = 最小 member `NodeId` 昇順 — 旧来の smallest-outstanding-ID tie-break と DAG spec で完全一致）を行い、(4) 各 region の member を **contiguous block** として intra-region order で emit する。
- `intra_region_order`: region 内部の **schedule quantum 結合済み domain**（`SCHEDULE_BOUND_DOMAINS` = 現状 `Audio` のみ）の `EdgeDelay::Zero` edge のみを same-quantum 依存として Kahn 順序付け（`NodeId` tie-break）。bound-domain の内部 edge で後ろ向きに残るものは必ず `Explicit`/`Declared`（delay 宣言済み = delay line で honor 可能）— D6-1 delay honesty の構造的基盤。bound-domain の internal zero 部分グラフは validated spec で必ず acyclic（`judge_feedback_scc` の remainder 検査が domain ごとの zero-only cycle を拒否する）ため Kahn は全 member を順序付け、leftover append は防御的 deterministic fallback（`ValidatedGraph` 経由では到達不能）。**unbound domain（Control/TimedEvent）の `Zero` edge は same-quantum 制約を持たない** — それらの quantum 基準は未決（Deferred 表の「Control/TimedEvent domain の delay quantum の物理基準」行）であり、node order が拘束するのは bind 済み quantum のみ。非 Audio SCC は評価器が `Unsupported` に固定し compiler も全 non-zero edge を拒否するため、現時点で実行可能性への影響はない。
- レビュー指摘対応: 当初実装は全 domain の internal `Zero` edge を same-quantum 依存に含めていたが、Judge 反例（Audio `Zero` A→B と Control `Zero` B→A の cross-domain zero cycle — per-domain projection は双方 acyclic で admit されるが、NodeId 順 fallback で Audio edge が backward かつ delay 宣言なしになり得る）により、bound-domain 限定へ修正。fb_021/fb_022 が insertion order 両方向の決定的挙動を固定する。
- `ScheduleRegion { members }` + `StableHandleMap::regions()` — condensation supernode を schedule 順で公開。`regions()` は `node_order()` の分割であり、全 region の `members` 連結は `node_order()` と一致する（singleton region = 通常の DAG node、multi-member = bounded scheduling が単位として扱う cyclic 構造）。node-level SCC は domain SCC の上位視点であり、`feedback_sccs()`（per-domain admissibility 記録）とは別の構造事実 — domain を跨いで merge され得る点に注意（fb_021/fb_022 が cross-domain zero cycle での bound-domain ordering を固定）。
- `validate::tarjan` を `pub(crate)` 化して mapping と共有（SCC アルゴリズムの重複実装を回避）。

### 安全契約（honesty rules 維持）

- schedule order は構造的事実の形式化であり、実行可能 plan ではない — bounded pass・feedback delay line・`CompiledPlan`/`LoopReport` 格納は依然として未実装。`Compiler` は全 non-zero `EdgeDelay` を upfront `UnsupportedEdgeDelay` で拒否し続け、`LoopAssessor` の verdict 規則は不変。
- `FeedbackValidator`/`ValidatedGraph`/`StableHandleMap` の doc を「暫定 fallback」から「formal condensation-DAG schedule order（schedule shape であり executable plan ではない）」へ整合。

### 検証

- `feedback_ex.rs` fb_016–fb_022: admitted pair の contiguous region・bound-domain zero-edge 駆動の intra-region order（ID 順ではないことを fb_017 で固定）・独立 domain region の分離・self-loop singleton・DAG spec での legacy/feedback validator 同一順序・cross-domain zero cycle での bound-domain ordering（fb_021/fb_022 — Judge 反例の insertion-order 反転を含む）。`assert_bound_domain_zero_edges_forward`/`assert_regions_partition` helper で delay honesty（bound-domain 限定）と partition 不変条件を機械検査。
- `mise run check/lint/test ruviform-graph` Pass。`node_order`/`regions` は additive で既存 consumer（`ruviform-audio` compile の DAG 経路）に影響なし — `mise run check/lint/test ruviform-audio` も Pass。

### 次 Slice への引き継ぎ（残件）

- bounded scheduling 方式の実測 → ADR（block 量子化 / span 細分化 / sub-block / multi-pass）。`regions()` が pass 境界の構造的入力になる。
- feedback delay line 実行意味論（ring・pass 内 cursor・delay honesty）と `CompiledPlan`/`LoopReport` への格納、`LoopAssessor` の compile 統合判断 — **実行経路を開く変更は capability gate を通る形でのみ**。
- gain 合成則の実測確定（現行は暫定 product）、`LoopLatency` 合成・宣言 channel、`FeedbackResourceBudget` 数値の PoC/Benchmark 策定、`max_loop_passes`/`max_segments` の消費側実装、epoch/plan-swap carry-over 既定、Offline exact vs RT 境界の実測と `Verified` scope 確定。

## Slice 5 実施記録（2026-12-12 — feedback cost model 実測 PoC）

Issue #316 改訂本文の次 Slice（Slice 4 引き継ぎの「bounded scheduling 方式の実測 → ADR」の実測側）。`FeedbackResourceBudget` の CPU モデル（`max_loop_passes × |SCC member| × per-node process cost`、Slice 1 予算枠組み）と bounded scheduling ADR が要求する**単価係数**を、既存 primitive のみで計測する additive な bench harness を追加した。実行経路は開かない — `Compiler` の upfront `UnsupportedEdgeDelay` 拒否と `LoopAssessor` verdict 規則は不変であり、本 Slice が産出するのは計測値であって Scheduling 方式や budget 数値の決定ではない（Deferred 表の当該行は「実測入力が揃った・値は未決」のまま）。

### 構成

- `ruviform-audio/src/typed/feedback_cost_poc.rs`（`#[doc(hidden)] pub mod` — `ruviform-rt` の `observability_poc`・`ruviform-audio-plugin-bridge` の `control_delivery_poc` と同じ containment 形状）: chain/fan-in/merge-pair/feedback-cycle の `GraphSpec` builder、per-channel gain `GraphProcessor` + `NodeFactory`、`activate`（compile→publish）、`feed`/`drive_callback`/`feed_scratch` の callback 駆動 helper、`verified_contract`/`dsp_feedback_capabilities`/`generous_budget` の assessor fixture。unit test 6 件が fixture の DSP 正しさ（gain^N・fan-in 和・PDC ring 1 本・assess `Stable`・`process_add` の delay 誠実性）を固定する。
- `crates/ruviform-audio/benches/feedback_cost_poc.rs`（criterion `0.8.2` dev-dep + `[[bench]] harness = false` — rt/math PoC と同一 pin 方針）: `process_chain`（node {1,2,4,8,16} × frames {64,128,256,512}）、`process_fanin`（branch {2,4,8} × frames {128,512}）、`process_pdc_edge`（PDC ring delay {0,64,…,16384} @512 frames）、`delayline_ring`（raw `DelayLine::process_add`、delay {1,…,65536} × frames {64,512}）、`validate`（legacy `Validator`/`FeedbackValidator` on DAG {8,32,128} node + SCC {2,…,32} member）、`assess`（`LoopAssessor` on k-member SCC {2,…,32}、全 member `Stable` 宣言 contract）。
- 計測単位: `process_*` は 1 callback（pattern refill + boundary feed + `RtRuntime::process`）を K 回/iteration で ~8192 sample/iteration、`delayline_ring` は stereo edge（両 channel `process_add`）あたり同量、`validate`/`assess` は 64 回/iteration。時間 budget は `rt_observability_poc` と同形（warm-up 300ms・measurement 1s・sample 20）。

### 実測結果（median、環境ブロックは evidence 参照 — i9-9900K / Win11 / rustc 1.99.1 / criterion 0.8.2）

| 計測 | 結果 |
| --- | --- |
| chain callback（feed+schedule+gain） | 1 node @512 frames stereo ≈ 1.40µs/callback、16 node ≈ 2.76µs — **per-node marginal ≈ 30–90ns/node/callback**（frames 依存 — 固定 ~21ns/node + ~0.067ns/sample/node にほぼ分解できる。f64→f512 で amortize） |
| fan-in 追加 branch 限界費 | **~72–192ns/branch/callback — 追加 branch 1 本（gain node 1 + Sink merge edge 1）の合計限界費**。同 frames の chain node marginal（n1→n16 傾き ~38ns@128f・~90ns@512f）を差し引いた merge 固有分は ~34–102ns/branch/callback、合計は chain node の ~1.9×（128f）/~2.1×（512f）— scratch materialize + K-edge sum の追加 traffic |
| PDC ring edge（in-situ） | `d0` baseline 13.86µs/iter → `d64`〜`d16384` 全て ≈70µs/iter — **1 ring edge で +6.8–7.1ns/sample/callback、delay 深度にほぼ非依存** |
| raw `DelayLine::process_add` | **≈6.95ns/sample、delay {1..65536} × frames {64,512} で完全に flat** — in-situ PDC delta と一致（cross-validate）。深度非依存は全掃引点で確認された測定値として記録するに留め、原因機構（cache residency・prefetch・access pattern 等）は本計測では分離していないため言及しない。sub-block delay quantum も per-sample コストは同じ —「最小 delay 粒度」の方式判断材料 |
| `Validator`（DAG） | n8 ≈11µs・n32 ≈47µs・n128 ≈267µs per validation |
| `FeedbackValidator`（DAG） | 同 spec で **+24–37%**（median 比 per-n: n8 +27.6%・n32 +36.9%・n128 +24.5%、n128 feedback ≈332µs）— SCC pass の上乗せ。admissible SCC k{2..32}: 5.1→73.4µs per validation（member 16× に対し時間 ~14× — ほぼ線形） |
| `LoopAssessor::assess` | k{2..32} で 0.24→2.69µs per assessment（~85ns/member + 固定費）— compile 側コストは plan 規模に対し軽微 |

予算モデルへの含意（数値の確定は Deferred のまま）: feedback loop の per-callback コストは `|SCC member| × per-node marginal` に **delay edge 毎 ~7ns/sample** が加わる — gain node の per-sample marginal（~0.07–0.09ns）の **~80–100 倍** であり、bounded scheduling の CPU 見積もりでは delay line traffic が支配項になる。ring 深度はこの機種・容量範囲でコストを変えないため、`max_edge_delay_frames`/`max_total_delay_frames` の buffer 予算と CPU 予算は独立に効く。

### 正直性ルール（honesty rules）

- 計測した経路は全て本番経路 — fixture は `Compiler`→`publish`→`RtRuntime::process` を通り、ring bench は PDC merge path と同一の `DelayLine::process_add` を呼ぶ。surrogate・再実装は計測していない。
- `process_add` が測るのは PDC ring の read+add+write traffic のみ — 将来の feedback ring は同じ per-sample memory-access class を持つが、cursor/pass 規律は scheduling slice の決定事項であり、本計測は bandwidth 項のみを bound し pass/segment 政策 overhead を主張しない。
- `FeedbackResourceBudget` は caller 指定のまま — bench は wall-clock median を出すだけで budget 値を assert しない。数値確定は後続 slice の ADR。
- 計測は測定機の wall-clock — 再現コマンドと環境ブロックを `evidence/rf316/feedback_cost_poc-bench-2026-12-12.txt` に保存。絶対値の一般化はしない。

### 検証

- `feedback_cost_poc.rs` module test 6 件（fixture DSP 正しさ + `process_add` delay 誠実性）Pass。
- `cargo bench -p ruviform-audio --bench feedback_cost_poc` 完走 — evidence は上記ファイル。`mise run check/lint/test ruviform-audio` + downstream Pass（Verification Notes 参照）。

### 次 Slice への引き継ぎ（残件）

- bounded scheduling 方式の決定 → ADR: 本計測が ring/edge/node/validate/assess の単価入力を供給済み。残るは方式選択（block 量子化 / span 細分化 / sub-block / multi-pass）と pass/segment 政策 overhead の見積もり — `regions()` が pass 境界の構造的入力。
- feedback delay line 実行意味論（ring・pass 内 cursor・delay honesty）と `CompiledPlan`/`LoopReport` への格納、`LoopAssessor` の compile 統合判断 — **実行経路を開く変更は capability gate を通る形でのみ**。
- gain 合成則の実測確定（現行は暫定 product）、`LoopLatency` 合成・宣言 channel、`FeedbackResourceBudget` 数値の PoC/Benchmark 策定（本 Slice の単価を入力に使用）、`max_loop_passes`/`max_segments` の消費側実装、epoch/plan-swap carry-over 既定、Offline exact vs RT 境界の実測と `Verified` scope 確定。

## Slice 6 実施記録（2026-12-12 — bounded scheduling 方式決定 ADR）

Issue #316 改訂本文の次 Slice（Slice 5 引き継ぎの「bounded scheduling 方式の決定 → ADR」の決定側）。Slice 5 の cost model 実測（`evidence/rf316/feedback_cost_poc-bench-2026-12-12.txt`）を入力に、4 候補（block 量子化 / span 細分化 / sub-block・per-sample / multi-pass）と派生案を比較し、**block 量子化** を採用する ADR `docs/adr/issue-316-feedback-bounded-scheduling.md`（ADR-20261212-rf316-feedback-bounded-scheduling、accepted）を追加した。文書のみの変更 — コード・契約型・compile/runtime 経路は一切変更せず、execution path は閉じたまま（`UnsupportedEdgeDelay`・`LoopAssessor` verdict 規則は不変）。

### 決定の骨子（ADR D1–D5 の要約）

- **v1 mode = block 量子化**: admissible SCC（cyclic `ScheduleRegion` — multi-member、または self-edge を持つ singleton）は callback ごとに intra-region order で member を 1 pass・1 segment 実行。`max_loop_passes`/`max_segments` は構造的に 1 で、sub-block mode の bound 語彙として温存。
- **edge の実行分類は schedule 位置**: `pos(from.node) >= pos(to.node)`（self-loop 含む）の closing edge は `quanta >= max_frames`（Audio では quanta=frames 恒等）を要求し、producer `process` 直後に現出力を流し込む post-producer feed の専用 ring で実効 delay = 宣言 quanta に厳密一致。forward edge（`pos(from) < pos(to)` — DAG edge・inter-region・region 内 forward `Explicit`）は既存 `DelayLine::process_add` 系の inline-feed で任意 `quanta >= 1`（sub-block 可）。
- **sub-quantum closing delay は defined failure**: `LoopAssessment::Unsupported` 系（`reason: &'static str` のため型追加不要）。consumer remedy は delay redesign / sub-block mode 待ち / loop 不採用 — `RequiresUserDecision` ではなく capability 不足の `Unsupported`。
- **棄却した案**: multi-pass whole-block（node 内部状態が pass 数倍進行し意味論を壊す + D6-2 の solver 反復に抵触）、transport span 細分化（musical/transport 区切りと delay quantum の関心事混同 + O2 と同じ契約障害）、silent block 丸め（宣言≠実効で honesty rules 違反）、stale-slot consumer feed（可変 callback で実効 delay が変動）。
- **Deferred のまま**: sub-block mode（segment-safe processor 契約・sub-block I/O window・segment overhead 実測が前提 — 棄却ではなく将来 mode）、budget 数値（CPU モデルは closed-form 化・係数は Slice 5 実測値・値は未決）、gain 合成則・`LoopLatency`・epoch carry-over・Offline 境界・非 Audio quantum・ClockContext。

### 検証根拠（honesty rules）

- delay honesty・bounded work・deterministic order・warm-up・RT noalloc の D6-1〜5 は、post-producer feed ring + 既存 `DelayLine`/`StableHandleMap`/`GraphRuntime` 機構の構成として ADR で検証 — schedule の偶然に依存しない。
- 性能記述は Slice 5 の実測係数（ring ~6.95ns/channel-sample 深度非依存・node marginal ~21ns 固定 + ~0.067ns/channel-sample 変動項・fan-in ~72–192ns/branch/callback）のみを引用し、新規の性能主張・未計測値の断定はしていない。budget 数値は据え置き。
- `mise run fmt-check` Pass（prek file hygiene 含む）。Rust test は対象外（文書のみの変更 — POLICIES §5）。

### 次 Slice への引き継ぎ（残件）

- scheduling-quantum gate の assessor/compile 実装（closing edge `quanta < max_frames` → `Unsupported`、forward edge は任意 quanta 維持）と `LoopAssessor` の compile 統合判断。
- feedback delay line 実行意味論（post-producer feed 点・consumer 履歴 read・ring capacity・channel map 合成・warm-up/epoch 規則）と `CompiledPlan`/`PreparedPlan`/`LoopReport` への格納 — **実行経路を開く変更は capability gate を通る形でのみ**。
- 汎用 Test Node（FB-A〜FB-E）と独立 Oracle 検証（delay honesty・bounded work・determinism・warm-up・sub-block 負例）。
- budget 数値の確定（Scenario + 対象 hardware の実測後）、gain 合成則・`LoopLatency`・epoch carry-over・Offline 境界・非 Audio quantum・ClockContext の各 Deferred 項目。
- sub-block mode（O2）は Scenario が sub-block delay を要求した時点で segment-safe 契約・I/O window・overhead 実測の独立 Slice として再検討。

## Slice 7 実施記録（2026-12-12 — scheduling-quantum gate in `LoopAssessor`）

Issue #316 改訂本文の次 Slice（Slice 6 引き継ぎ・ADR Leftover 1 の assessor 側）。ADR D2/D3 の block-quantized 規則を `LoopAssessor` へ実装した: SCC の schedule region 内で `EdgeDelay::Explicit` かつ closing（`pos(from.node) >= pos(to.node)`、self-loop 含む）の edge が `quanta < max_frames` なら `LoopAssessment::Unsupported { reason: "feedback delay below the block scheduling quantum" }`。forward edge は任意 `quanta >= 1` を維持し、`quanta == max_frames` の境界は inclusive。compile 経路は不変 — `Compiler` の upfront `UnsupportedEdgeDelay` 拒否はそのままで、execution path は閉じたまま。

### 変更内容

- `ruviform-graph`（additive）: `EdgeScheduleClass::{Forward, Closing}` と `StableHandleMap::edge_schedule_class(&Connection)` を追加 — ADR D2 の forward/closing 区別の authoritative 実装を schedule owner である mapping 層に 1 箇所だけ置く。`Option` 返し（未 schedule endpoint は `ValidatedGraph` 経由では到達不能）。`lib.rs` export 追加。
- `ruviform-audio` `LoopAssessor`:
  - `assess_scc` に scheduling-quantum gate を追加 — 非 `Audio` domain の `Unsupported`（quantum 未結合）に次ぐ判定で、contract 収集より前に評価する（構造的実行可能性が安全性評価に先行）。違反時は `Unsupported` — `RequiresUserDecision` でも silent quantization でもない defined failure。
  - gate の scope は **SCC の schedule region 全体**（SCC membership のみではない）: region 内の `scc.domain` の `Explicit` edge で両端点が region member かつ closing のものを検査する。member→非 member の backward edge や同一 region 内の別 domain-SCC 間 edge も region の single-pass 実行を同じく不誠実にするため。`node → region index` の map を `assess` で 1 度だけ構築して `assess_scc` へ渡す。
  - `max_frames` が delay-line headroom に加え scheduling quantum の役割を持つことを field/getter doc に明記。
- compile 統合判断（ADR Leftover 1 の残り）: 分類規則は `StableHandleMap::edge_schedule_class` に集約し、quantum 閾値 `quanta >= max_frames` は `LoopAssessor` が適用する。execution path 開放 Slice（Leftover 4）では `Compiler` が同一 classifier + 同一閾値を plan 全域の `Explicit` edge へ適用する形とし、`LoopAssessor` を compile から呼ぶ形は取らない — assessor は SCC verdict を返す解析器であり、compile は SCC を持たない region の backward edge も含む plan 全域の分類を必要とする。**本 Slice では compile 側の変更なし**（全 non-zero edge 拒否を維持）。

### verdict への影響（既存 fixture の更新）

gate は closing edge の `quanta < max_frames` を `Unsupported` にするため、従来 sub-block quanta（64/16/8）で `Stable`/`RequiresUserDecision` を期待していた `typed_loop_assessment.rs` の fixture を `explicit(1024)`（`MAX_FRAMES = 512` 超）へ更新し、budget 期待値を 576 → 1536 に修正した。`feedback_cost_poc` の `CYCLE_QUANTA`/cycle fixture も `MAX_FRAMES`（boundary）へ — `assess` bench が測る all-pass `Stable` 経路を維持するため。`control_pair_spec`（非 Audio → domain `Unsupported` が先行）と `legacy_validator_graph_carries_no_sccs`（assessor 未到達）は不変。

### 追加テスト

- `feedback_ex.rs` fb_023: `edge_schedule_class` が pair の zero edge = Forward・explicit back edge = Closing・self-loop = Closing・DAG explicit edge = Forward を返すこと。
- `typed_loop_assessment.rs` 6 件: sub-quantum closing → `Unsupported`（verified contracts でも gate が先行）、`quanta == max_frames` boundary で `Stable`、両 `Explicit` pair の forward sub-block edge（`Explicit(8)`）維持、self-loop sub-quantum → `Unsupported`、**region scope の固定**（`{a,c}` Audio SCC + Control 経由で同一 region に入る非 member `d` の `d→a` closing edge が SCC を `Unsupported` にし、quantum 到達で `Stable` に戻る）、per-region 帰属（2 region で片方のみ gate）。

### 検証

- `mise run fmt-check` Pass。
- `mise run check/lint/test ruviform-graph`・`ruviform-audio` Pass（`typed_loop_assessment` 22 件・`feedback_ex` 23 件を含む）。downstream `ruviform-audio-test`・`ruviform-audio-plugin-bridge`（check/test）Pass、`mise run test-rt` Pass — assessor は非 RT compile/publish 側であり no-alloc lane は不変。
- 未計測の性能主張なし — gate は `assess` あたり SCC ごとに spec edge を 1 回走査するのみで、係数は Slice 5 実測値のまま。`assess` bench の計測値は gate 追加後に再測していない（次回 bench 実行時に反映される）。

### 次 Slice への引き継ぎ（残件）

- feedback delay line 実行意味論（post-producer feed 点・履歴 read・ring capacity・channel map・warm-up/epoch/plan-swap reset）と `CompiledPlan`/`PreparedPlan`/`LoopReport` 格納 — execution path 開放は capability gate 設計確定まで禁止。
- compile 側への同一規則適用（Leftover 4 の開放 Slice で `edge_schedule_class` を plan 全域へ — SCC を持たない region の backward `Explicit` edge は assessor では verdict を持たず compile gate が拾う）。
- region-scope の closing edge の ring 需要（`quanta + max_frames`）は現状 `max_total_delay_frames` の SCC-internal 会計に含まれない — ring 割当て実装時に budget 会計と整合させる。
- 汎用 Test Node + 独立 Oracle、budget 数値、gain 合成則・`LoopLatency`・epoch carry-over・Offline 境界・非 Audio quantum、sub-block mode（O2）前提調査。

## Slice 8 実施記録（2026-12-12 — feedback ring 契約 + plan 格納 + region-scope delay 会計）

Issue #316 改訂本文の次 Slice。ADR Leftover 2・3 の契約/格納側と、Slice 7 引き継ぎの budget 会計 gap（region-scope の ring 需要が SCC-internal 会計に含まれない件）を実施した。execution path は閉じたまま — `Compiler` の upfront `UnsupportedEdgeDelay` 拒否は不変で、admissible SCC は必ず `Explicit` edge を持つため `PreparedPlan::feedback` は現状常に empty（格納形の固定のみであり、実行を開かない）。

### 変更内容

- `ruviform-audio` `typed::feedback`（additive）:
  - `FeedbackRingSpec` — post-producer feed ring 1 本分の非 RT plan metadata: `connection`・`input`（bound input port — `DelaySpec::channels` と同じ規約）・`channels`・`delay_frames`・`capacity_frames = delay_frames + max_frames`。feed（producer `process` + output `mark_written` 直後に channel map 経由で push）・read（consumer materialize が履歴を加算する read-only 経路）・capacity・warm-up/epoch/plan-swap reset（`DelayLine::configure` の zero-fill 先例に倣い deterministic silence）の実行契約を doc で固定。PDC `DelayLine` とは別 bounded-state class であり `total_latency`/`DelaySpec` に合算しない（設計 D7）。
  - `FeedbackRingSpec::closing(graph, max_frames)` — `EdgeScheduleClass::Closing` の `Explicit` edge 毎に 1 spec を connection 宣言順で導出。構造的導出のみ（quantum gate・budget 判定は `LoopAssessor` の責務のまま分離）。`Audio` port のみ ring を出す — Control/TimedEvent の quantum 基準は未決（Deferred）で ring を生成しない。
  - `FeedbackRingSpecError::Inconsistent` — validated graph 経由では到達不能な不整合を黙殺しない defined failure（`CompileError::Inconsistent` と同じ規則）。`FeedbackRingSpecError::CapacityOverflow` — `delay_frames + max_frames` が `u64` を超える場合の defined failure（saturated capacity は `u64::MAX` budget を通過し得るため checked arithmetic で拒否）。
  - `FeedbackPlan { reports, rings }` — `PreparedPlan::feedback` が持つ payload 形。`reports` は `Stable` 評価された SCC の `LoopReport`（`feedback_sccs()` 順）、`rings` は `FeedbackRingSpec::closing` の出力（connection 宣言順）— plan 公開は全 assessment `Stable` が前提（設計 D8）。
- `PreparedPlan::feedback: FeedbackPlan` を追加（compile.rs・runtime.rs の構築箇所は `Default` — 上記のとおり現状到達不能な格納形であり、開放 Slice が充填する）。
- `LoopAssessor` の delay 会計を **schedule region scope** へ修正（Slice 7 引き継ぎ残件）: 従来は SCC membership 内の `Explicit` edge のみ計上していたが、quantum gate と同じ region scope — 両端点が同一 schedule region にある全 `Explicit` Audio edge が `quanta + max_frames` を需要とする。member→非 member の closing edge も region の single-pass 実行に同じ ring を要するため。`max_edge_delay_frames` は SCC の region の最大 edge 需要、`max_total_delay_frames` は全 region-internal edge の総和（region は node order を分割するため各 edge は 1 度だけ計上）。`FeedbackResourceBudget` の field doc を region scope に合わせて更新。delay demand の `quanta + max_frames`・合計は checked arithmetic — overflow は saturated 値が `u64::MAX` budget を通過し得るため、overflow flag で plan-level `ResourceBudgetExceeded` の defined failure にする（`needed` は `usize::MAX` 飽和の下限値）。

### 追加テスト

- `typed_feedback_plan.rs` 8 件: closing 導出（`Zero`+`Explicit` pair で 1 ring・`channels=2`・`capacity=delay+max_frames`）、forward `Explicit` edge の除外、Control domain の除外、inter-region `Explicit` bridge の除外（2 region の closing edge のみ・宣言順）、capacity overflow の defined failure（`CapacityOverflow`）、acyclic spec で空、`PreparedPlan::feedback` が `Default` で compile が依然 `UnsupportedEdgeDelay` で拒否、Stable 評価 spec と ring の対応。
- `typed_loop_assessment.rs` +3 件: `assess_delay_demand_scoped_to_schedule_region`（SCC 非 member の region-internal `Explicit` edge が per-loop/plan-level 双方の budget に計上）と、delay demand の checked arithmetic — edge 単位 overflow（`quanta=u64::MAX`）と合計 overflow（2 edge の和が `u64` 超過）の双方が plan-level `ResourceBudgetExceeded` の defined failure になることを固定（`u64::MAX` budget でも saturated demand がすり抜けない）。

### 検証

- `mise run fmt-check` Pass。
- `mise run check/lint/test ruviform-audio` Pass（`typed_feedback_plan` 8 件・`typed_loop_assessment` 26 件を含む）。downstream `ruviform-audio-test`・`ruviform-audio-plugin-bridge` の check/test と `mise run test-rt` も Pass — 追加物は全て非 RT の plan metadata/解析であり no-alloc lane は不変。downstream `lint` は `ruviform-audio-plugin-bridge` Pass・`ruviform-audio-test` のみ Fail（既存 `clippy::doc_markdown`・`clock_fit.rs` 未変更・scope 外 — 下記補足参照）。
- **toolchain 注意**: 本 worktree の test binary 検証は rustc **1.99.1** で実施（CI pin `mise.ci.toml` の 1.99.x 系に合わせ `.mise.local.toml` で local pin、commit 対象外）。環境既定の rust "latest" = 1.100.1（2026-11-25）では本 slice 無関係の既存 test（`clock_fit`・`rt_contract`・`control_chunk_delivery`・plugin-bridge lib 等、trivial な assertion test を含む）が軒並み `STATUS_ACCESS_VIOLATION` で crash する toolchain regression を確認 — clean `origin/main` で変更 stash 状態でも再現、mbx 非経由の real rustup cargo でも再現、1.99.1 との A/B で 1.99.1 のみ Pass。mbx cache ・本 slice の変更とは無関係の環境要因。
- 補足: `mise run lint ruviform-audio-test` は clippy 1.99.1 で `clock_fit.rs:1014` の `doc_markdown`（backtick 不足）を検出し Fail — 同ファイルは本 slice で未変更の既存 lint drift であり、downstream lint は本 slice の必須 lane ではないため scope 外として記録のみ。
- 未計測の性能主張なし — ring spec は compile 時 metadata であり実行機構・係数は未実装/未計測のまま（Slice 5 実測係数を予算根拠としてのみ継続利用）。

### 次 Slice への引き継ぎ（残件）

- feedback delay line の RT 実行意味論（post-producer feed 点・履歴 read・ring の arena 配置・warm-up/epoch/plan-swap reset の runtime 実装）と `FeedbackPlan` の充填 — **execution path 開放（ADR Leftover 4）は capability gate 設計確定まで禁止**。開放 Slice では `Compiler` が同一 classifier + 同一閾値を plan 全域の `Explicit` edge へ適用し、assessor verdict + `FeedbackRingSpec::closing` で `feedback` を埋める。
- 汎用 Test Node + 独立 Oracle、budget 数値、gain 合成則・`LoopLatency`・epoch carry-over・Offline 境界・非 Audio quantum、sub-block mode（O2）前提調査。

## Verification Notes

- [x] `mise run fmt-check` Pass（`cargo fmt --all -- --check` + prek file hygiene: trailing whitespace・EOF・mixed line endings・YAML/TOML）
- [x] 既存 #184/#195 契約（`EdgeDelay::Zero`/`Declared` の意味・default-deny の全 cycle 拒否・`ValidatedGraph` DAG 保証・ex_001〜ex_006 期待・`UnsupportedEdgeDelay`）を変更していない（additive 設計のみ・非破壊）
- [x] Zero-total-delay cycle の Reject を緩める設計でないこと（`DelayAmount >= 1` 強制・`Declared` は量子証明に使えない・per-domain 判定）
- [x] `Explicit` 除去後の残りが DAG でも、SCC が `Declared` edge を含む混在 cycle（例: `Explicit` + `Declared` で閉じる cycle）を `DelayedCycleUnsupported` で拒否する判定規則が明記されていること
- [x] DSP Feedback と Control Modulation が `(domain, class)` の独立 capability で分離されていること
- [x] 未決・要実測/要 Scenario 項目が Deferred Design Concerns に全て列挙され、具体 Scenario・予算数値・Scheduling 方式の実証を主張していない
- [x] `docs/designs/README.md` index に本書の行が追加されている（既存慣行どおり active tier 末尾へ 1 行追加。全量 `index apply` の再生成は本 slice の対象外）
- [x] Issue #316 コメントで「2026-11-13 Stage 1 — Deferred」記述と新 POLICIES.md の整合、および 2026-12-11 Issue 本文改訂（旧 Activation Gate 廃止・Issue 内で PoC/実装/検証まで独立して進行）への追従を記録

Slice 2（node contract 型骨格）:

- [x] `FeedbackContract`/`GainBound`/`ClippingPolicy`/`StabilityClaim`/`LoopAssessment`/`LoopReport`/`LoopLatency`/`FeedbackResourceBudget` + `GraphProcessor::feedback_contract()` が additive に実装され、既定 `Unspecified` が silent admission を許さないこと
- [x] compile 経路が不変であること — `Compiler` の upfront `UnsupportedEdgeDelay` scan・zero-delay cycle 拒否・default-deny capability を維持し、FeedbackValidator-admitted cyclic spec が実行に進む経路を新設していない（型は inert metadata）
- [x] `GainBound::Bounded` が variant-level `#[non_exhaustive]` + `GainBound::bounded` で有限・非負を構築時に強制すること
- [x] `mise run check/lint/test ruviform-audio` Pass、downstream `ruviform-audio-plugin-bridge`/`ruviform-audio-test`（check/lint/test）と他 direct dependents（`ruviform-plugin-host`/`ruviform-plugin-test-vst3`/`ruviform-plugin-test-clap` check）Pass

Slice 3（`LoopAssessment` 評価）:

- [x] `FeedbackValidator` が admit した SCC が `FeedbackScc` として `ValidatedGraph::feedback_sccs()` に deterministic 記録され、legacy `Validator`/acyclic spec では空であること（`feedback_ex.rs` fb_012〜fb_015）
- [x] `LoopAssessor` が admitted cyclic spec に対し `LoopReport`/`LoopAssessment` を返し、contract 未定義 → `RequiresUserDecision`、class 不一致・capability 未許可・非 Audio domain → `Unsupported`、gain/budget 超過 → `ResourceBudgetExceeded` を deterministic に返すこと（`typed_loop_assessment.rs` 16 case）
- [x] 未検証を Pass に見せないこと — `Unspecified`/`Declared`/`Unknown` stability・`ParameterDependent`/`Unbounded` gain・`ClippingUndeclared` が全て `LoopDecisionReason` に記録され `Stable` にならない。member 個別は全て `Bounded` でも積が `f32` 範囲を overflow した合成 gain は `GainCompositionOverflow` で `RequiresUserDecision`（`Stable` にしない）。`LoopReport.latency` は常に `Undetermined`
- [x] compile path が不変であること — 評価器は compile/runtime から呼ばれず、同一 admitted spec が `Stable` 評価されても `Compiler` は `UnsupportedEdgeDelay` で拒否し続ける（実行経路を開かない）
- [x] `mise run check/lint/test`（ruviform-graph + ruviform-audio + 影響 downstream）Pass

Slice 4（condensation DAG schedule 正式化）:

- [x] `StableHandleMap` の node order が node-level SCC の condensation DAG 上の正式順序（region 間 Kahn + bound-domain `Zero`-edge-aware intra-region order）になり、`regions()` が `node_order()` の deterministic な分割を返すこと（`feedback_ex.rs` fb_016〜fb_022）
- [x] DAG spec の `node_order()` が従来の Kahn smallest-outstanding-ID 順と bit 同一であること（fb_020 で legacy/feedback validator の一致を固定）— additive であり既存 consumer の schedule は不変
- [x] intra-region で schedule quantum 結合済み domain（現状 Audio）の `EdgeDelay::Zero` edge が必ず forward に並ぶこと（bound-domain backward edge は必ず delay 宣言済み — delay honesty の構造的基盤）、`regions()` の `members` 連結が `node_order()` と一致すること（fb_016〜fb_019, fb_021/022 の helper で機械検査）。unbound domain の `Zero` edge は same-quantum 制約を持たず、intra-region honesty は各 domain 契約の quantum 確定に委ねることを明記
- [x] compile path が不変であること — `regions()` は構造 metadata のみで、`Compiler` の upfront `UnsupportedEdgeDelay` 拒否・`LoopAssessor` の verdict 規則・execution 経路の非開放を維持
- [x] `mise run check/lint/test`（ruviform-graph + 影響 downstream ruviform-audio 他）Pass

Slice 5（feedback cost model 実測 PoC）:

- [x] `feedback_cost_poc` module（`#[doc(hidden)]`）+ criterion bench が additive に追加され、既存 primitive（`Compiler`/`RtRuntime::process`/`DelayLine::process_add`/`Validator`/`FeedbackValidator`/`LoopAssessor`）のみを計測し surrogate・再実装を含まないこと
- [x] compile path・`LoopAssessor` verdict が不変であること — execution path を開かず、`FeedbackResourceBudget` は caller 指定のまま（bench は budget 値を assert しない）
- [x] 実測値が再現可能な証跡を持つこと — `evidence/rf316/feedback_cost_poc-bench-2026-12-12.txt` に環境ブロック + criterion 全出力、再現コマンド `cargo bench -p ruviform-audio --bench feedback_cost_poc` を Slice 5 実施記録に記載
- [x] Deferred 表の整合 — 予算数値・Scheduling 方式・最小 delay 粒度の各行が「実測入力あり・値/方式は未決」のまま更新され、実測のない主張を追加していない
- [x] `mise run check/lint/test`（ruviform-audio + 影響 downstream）Pass、module test 6 件追加

Slice 6（bounded scheduling 方式決定 ADR）:

- [x] ADR が採用方式・却下理由・D6-1〜5 との整合を実測値のみで根拠づけて記述していること — Slice 5 の実測係数（ring ~6.95ns/channel-sample 深度非依存・node marginal・fan-in marginal・validate/assess 単価）のみを引用し、未計測の性能主張・budget 数値の断定をしていない
- [x] 決定が既存契約と整合し execution path を開かないこと — `Compiler` の `UnsupportedEdgeDelay` 拒否・`LoopAssessor` verdict 規則・`ValidatedGraph` DAG 保証は不変。sub-quantum closing delay は `Unsupported`（`&'static str` reason で型追加不要）に分類し `RequiresUserDecision` にしない
- [x] edge 分類の規則が deterministic に定義されていること — closing = `pos(from.node) >= pos(to.node)`（self-loop 含む、`node_order()` 位置比較のみ）、forward = それ以外。forward edge は任意 `quanta >= 1`（sub-block 可）、closing edge は `quanta >= max_frames`。Audio quanta = frames 恒等（`FormatMismatch` が sample_rate 一致を強制）を明記
- [x] `docs/adr/README.md` index に ADR 行が追加され、Deferred 表の「採用 Scheduling 方式」「Audio feedback の最小 delay 粒度」「CPU/Buffer/Latency 予算の数値」「実装・検証 Slice」行が決定済み/据え置きの状態に更新されていること
- [x] `mise run fmt-check` Pass（prek file hygiene 含む）。文書のみの変更のため Rust check/lint/test は対象外（POLICIES §5）

Slice 7（scheduling-quantum gate in `LoopAssessor`）:

- [x] ADR D2/D3 の規則が `LoopAssessor` に実装され、SCC の schedule region 内 closing `Explicit` edge の `quanta < max_frames` が `LoopAssessment::Unsupported`（defined failure — `RequiresUserDecision` でも silent quantization でもない）になること。forward edge は任意 `quanta >= 1` を維持し、`quanta == max_frames` の境界は inclusive（`typed_loop_assessment.rs` 6 case + `feedback_ex.rs` fb_023）
- [x] forward/closing の区別が `StableHandleMap::edge_schedule_class`（`node_order()` 位置比較・self-loop = Closing・inter-region = Forward）に 1 箇所で実装され assessor がそれを消費すること — 同一規則の重複実装なし。compile 統合判断は「開放 Slice で `Compiler` が同一 classifier + 同一閾値を plan 全域へ適用」に決定（`LoopAssessor` を compile から呼ぶ形は取らない）
- [x] gate の scope が SCC の schedule region 全体であること（SCC 非 member endpoint の closing edge も region の single-pass 実行を不誠実にする）— region fixture で `Unsupported`→quantum 到達で `Stable` の両方向を固定
- [x] compile path が不変であること — `Compiler` の upfront `UnsupportedEdgeDelay` 拒否・`LoopAssessor` の他 verdict 規則・execution 経路の非開放を維持（`assess_does_not_open_the_execution_path`・`g2_02_*` 不変）
- [x] `mise run fmt-check`・`check/lint/test`（ruviform-graph + ruviform-audio + 影響 downstream ruviform-audio-test/ruviform-audio-plugin-bridge）・`mise run test-rt` Pass。未計測の性能主張なし（gate は SCC あたり spec edge の 1 回走査のみ — `assess` bench 値は gate 追加後に未再測と明記）

Slice 8（feedback ring 契約 + plan 格納 + region-scope delay 会計）:

- [x] `FeedbackRingSpec` が post-producer feed ring の契約（feed/read/capacity `= delay_frames + max_frames`/channel map 合成/warm-up reset）を非 RT plan metadata として固定し、PDC `DelayLine` とは別 bounded-state class（`total_latency` 非合算・設計 D7）であることが doc と型で区別されていること
- [x] `FeedbackRingSpec::closing` が `EdgeScheduleClass::Closing` の `Explicit` Audio edge のみを connection 宣言順で導出し、forward/inter-region/非 Audio edge に ring を出さないこと（`typed_feedback_plan.rs` 8 case — quantum/budget 判定は `LoopAssessor` に残し導出は構造的。capacity overflow は `CapacityOverflow` の defined failure）
- [x] `PreparedPlan::feedback: FeedbackPlan` が additive な格納形として追加され、execution path 閉鎖中は常に `Default`（admissible SCC は `Explicit` edge を必須とし compile が全 non-zero edge を拒否）— `UnsupportedEdgeDelay` default-deny と `LoopAssessor` 非呼出の規則は不変
- [x] `LoopAssessor` の delay 会計が scheduling-quantum gate と同じ schedule region scope であること — region 内 `Explicit` Audio edge（SCC 非 member endpoint 含む）が `quanta + max_frames` で per-loop/plan-level 双方の budget に計上され、SCC-internal 会計との差分が `assess_delay_demand_scoped_to_schedule_region` で固定されていること
- [x] 未計測の性能主張がないこと — ring spec は compile 時 metadata であり RT 機構・係数は未実装のまま、Slice 5 実測係数のみを予算根拠として継続利用
- [x] `mise run fmt-check`・`mise run check/lint/test ruviform-audio`・`mise run check/lint/test ruviform-audio-plugin-bridge`・`mise run check/test ruviform-audio-test`・`mise run test-rt` Pass — いずれも rustc 1.99.1（CI pin 系、`.mise.local.toml` local override）で実施。**Fail を分離して記録**: `mise run lint ruviform-audio-test` は clippy 1.99.1 の既存 `doc_markdown`（`clock_fit.rs:1014`、本 slice 未変更）で Fail — 必須 lane ではなく scope 外の既存 drift として Slice 8 実施記録の検証節に記録。環境既定 rust 1.100.1 は無関係 test binary を `STATUS_ACCESS_VIOLATION` で crash させる toolchain regression（clean main 再現・real cargo 再現・1.99.1 A/B 済み）であり、本 slice とは無関係の環境要因
