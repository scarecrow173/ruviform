---
id: "ADR-20261212-rf316-feedback-bounded-scheduling"
type: "adr"
status: "accepted"
title: "Issue #316 Explicit Delay Feedback Graph — bounded scheduling mode（block 量子化）の決定"
created: "2026-12-12"
updated: "2026-12-12"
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
  implements: []
  implemented-by: []
  depends-on:
    - "realtime-contract-and-verification-policy.md"
    - "public-enum-non-exhaustive-policy.md"
    - "offline-determinism-scope.md"
    - "typed-multi-bus-graph-ir-placement-and-port-connection-validation-model-issue-18.md"
    - "m2-typed-graph-audio-runtime-placement-stateful-rt-ownership-and-activation-reti.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/designs/issue-316-explicit-delay-feedback-graph-design.md"
  refines: []
  refined-by: []
  derives-from: []
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "https://github.com/scarecrow173/ruviform/issues/316"
  defers: []
  deferred-by: []
metadata:
  adr:
    decision-makers: ["scarecrow173"]
    consulted: []
    informed: []
---

# Issue #316 Explicit Delay Feedback Graph — bounded scheduling mode（block 量子化）の決定

## Context and Problem Statement

Issue #316（RF-GRAPH-F01 Explicit Delay Feedback Graph / Bounded Scheduling）の設計文書
`docs/designs/issue-316-explicit-delay-feedback-graph-design.md` は D6 で bounded scheduling の
**契約不変条件**（delay honesty・bounded work・deterministic order・warm-up・RT noalloc）のみを
固定し、採用方式を「未決・要実測」として Deferred に残した。Slice 1〜5 で契約骨格
（`EdgeDelay::Explicit`/`DelayAmount`/`FeedbackCapabilities`/`FeedbackValidator`）、node contract
型（`FeedbackContract`/`LoopAssessment`/`FeedbackResourceBudget`）、`LoopAssessor` 評価器、
condensation-DAG schedule order（`StableHandleMap::regions()`）、および cost model 実測 PoC
（PR #1291、`evidence/rf316/feedback_cost_poc-bench-2026-12-12.txt`）が着地し、方式選択に必要な
計測入力が揃った。本 ADR はその方式決定を記録する。

現行の実行側の事実（全て実装済み・本 Slice では変更しない）:

- `RtRuntime::process` は `plan.schedule`（`StableHandleMap::node_order()` 順）を callback ごとに
  **1 pass** で走査し、各 `ScheduledNode` について input materialize（fan-in merge + PDC
  `DelayLine::process_add`）→ `GraphProcessor::process(frames)` を 1 回呼ぶ。
- `NodeIo`/`Slot`/`InputView`/`OutputView` は **whole-block I/O** のみを公開する
  （`channel() -> &[..frames]`）。sub-block の offset window は存在しない。
- `EdgeDelay::Explicit(DelayAmount{quanta})` の Audio quantum は **1 sample frame = 1 frame**
  （`FormatMismatch` が edge 両端の `sample_rate`/`sample_format` 一致を強制するため、quanta→frames
  の換算は Audio では恒等）。非 Audio domain の quantum 結合は依然未決で、`LoopAssessor` は
  非 Audio SCC を `Unsupported` に固定している。
- `Compiler::compile` は全 non-zero `EdgeDelay` を upfront `UnsupportedEdgeDelay` で拒否する。
  `LoopAssessor` は compile/runtime から呼ばれない純粋解析器であり、**execution path は閉じたまま**。
- `StableHandleMap` の intra-region order は bound-domain（現状 Audio）の `EdgeDelay::Zero` edge を
  same-quantum 依存として Kahn 順序付けするため、region 内で後ろ向きに残る edge は必ず delay 宣言済み
  （`Explicit`/`Declared`）— D6-1 delay honesty の構造的基盤は Slice 4 で確立済み。

## Decision Drivers

* **D6-1〜D6-5 の不変条件を構築的に満たすこと** — delay honesty は ring/cursor 構成で保証し、
  schedule の偶然に依存しない。収束反復・data-dependent 反復は禁止（D6-2）。
* **processor 契約を変えないこと** — `GraphProcessor::process` の whole-block 意味論を維持できる
  方式を優先する。sub-block 処理は全 feedback member に新しい「segment-safe」宣言を要求する
  契約拡張であり、Scenario の要求がない限り導入しない（YAGNI）。
* **実測値に基づくこと** — Slice 5 の計測（i9-9900K / Win11 / rustc 1.99.1 / criterion 0.8.2、
  `evidence/rf316/feedback_cost_poc-bench-2026-12-12.txt`）だけを性能根拠とし、未計測の性能を
  主張しない。計測値は測定機の wall-clock であり、絶対値の一般化はしない。
* **additive・default-deny の維持** — 既存契約（`UnsupportedEdgeDelay`、`LoopAssessor` verdicts、
  `ValidatedGraph` の DAG 保証、default-deny capability）を変えない。execution path を開く
  実装は本 ADR のスコープ外。
* **正直な delay 粒度** — 宣言 `quanta` と実効 delay が一致すること。量子化による暗黙の
  delay 変更・可変 latency は honesty rules（D10-5）に反するため許さない。

## Considered Options

### O1: Block 量子化 scheduling（**採用**）

feedback-closing edge（後述の位置判定）の `quanta` が plan の scheduling quantum
（`CompilerConfig::max_frames`）以上であることを compile/assessment の gate とし、admissible
SCC（`StableHandleMap::regions()` 上の cyclic 領域 — multi-member region、または self-edge を
持つ singleton region。singleton self-edge は spec の connection から検出する
`ScheduleRegion` の doc 規約どおり）を callback ごとに **1 pass**、intra-region order
で member を 1 回ずつ実行する。通常の DAG singleton 領域も同一規則（1 member・1 pass）で
処理されるため、mode は全 region に一様に適用される。feedback edge は producer の `process`
直後にその出力を ring へ流し込む **post-producer feed** の専用 delay line を持ち、consumer
の materialize は ring の履歴だけを読む。forward edge（DAG edge・region 内 forward `Explicit`
edge・inter-region edge）は既存の `DelayLine::process_add` inline-feed 機構をそのまま使う
delay line であり、**任意の `quanta >= 1`（sub-block を含む）を正確に honor できる** —
producer の現 callback 出力が consumer materialize 時点で存在するためである。

* delay honesty: closing edge の read window は `quanta >= max_frames >= frames` より
  全て既 feed 済みの履歴に落ち、consumer が観測する producer 出力は正確に `quanta` 前に
  生成されたもの — D6-1 を構築的に満たす。
* bounded work: region あたり pass=1・segment=1 で固定。per-callback 仕事量は
  `|members| × per-node marginal + |explicit edges| × ring traffic` の plan 定数 — D6-2 を満たす。
* 決定性・warm-up・RT noalloc: 順序は compile 時固定、ring は `DelayLine::configure` 先例の
  zero-fill で deterministic warm-up、ring/schedule は全て prepare 時確保で RT path は
  bounded copy のみ — D6-3/4/5 を既存機構のまま満たす。
* processor 契約不変: `process(frames)` の呼出形は feedforward node と同一。新しい宣言は不要。
* cost（実測係数からの構造的帰結）: feedback が feedforward schedule に上乗せするのは
  explicit edge 毎の ring traffic のみ — Slice 5 実測で **~6.95 ns/channel-sample・delay 深度
  非依存**（`process_add`、delay 1..65536 で flat）。per-node marginal は **~21ns 固定 +
  ~0.067ns/channel-sample/node**（Slice 5 stereo fixture の係数 — 変動項は `frames × channels`
  に比例）で DAG node と同一、multiplier は掛からない。係数からの概算例
  （**新規計測ではなく実測係数の算術**、i9-9900K 上の目安）: 2-node loop・stereo・512 frames・
  closing edge 1 本で node 分 `2 × (21 + 0.067 × 512 × 2) ≈ 179ns` + ring 分
  `6.95 × 512 × 2 ≈ 7.1µs`/callback — ring traffic が支配項（~97.5%）だが、48 kHz/512 frames
  の callback 期間 10.67ms に対し ~0.07% であり、この機種・条件での見積もりとしては十分小さい。
  `max_edge_delay_frames`/`max_total_delay_frames`（buffer 予算）は CPU 予算と独立に効く —
  ring 深度がコストを変えない実測結果と整合する。

* 欠点: feedback-closing delay の最小粒度は **1 block（= `max_frames`）** — 512 frames/48 kHz
  で約 10.7ms。短い delay（comb・waveguide・短い echo 相当）を要する Scenario は本 mode では
  `Unsupported` となる。sub-block 要求が出た場合は O2 の契約拡張が前提になる（Leftover 参照）。

### O2: Segment 量子化（sub-block）scheduling — **Deferred（将来 mode）**

callback を `segment <= min(closing quanta)` の区間へ分割し、region member を segment ごとに
1 回ずつ実行する。delay 粒度は segment サイズまで細かくできる（理論上 1 sample まで）。

* 必要な契約拡張が大きい:
  1. **segment-safe processor 契約** — `process(s)×K` が `process(frames)` と等価であることを
     node が宣言する必要がある。block 最適化・lookahead・block 内状態を持つ processor
     （FFT・block gain ramp 等）では成立しないため、全 feedback member に新しい opt-in
     declaration が必須になる。既存 `FeedbackContract` の fields では表現できない。
  2. **sub-block I/O window** — `NodeIo`/`Slot` の whole-block view を segment offset へ
     拡張するか、segment 単位の scratch/stamp 意味論を新設する必要がある。現在の
     `stamp == seq` の uninitialized-read audit は whole-callback 粒度であり、segment 単位の
     validity をどう表現するかは未設計。
  3. **segment overhead の実測** — per-segment の materialize/`NodeIo` 構築/process 呼出の
     固定費は未計測。`process(s)` 呼出ごとに ~21ns の固定項が segment 数だけ積まれ、変動項は
     segment の channel-sample 数に比例する構造的見積もりは立つが、materialize・stamp・
     RefCell borrow の segment あたり費用は本 Slice の bench 対象外。
* bounded work は `max_segments`（plan 定数）で抑えられるため D6-2 とは両立するが、
  上記契約拡張なしには実装不能 — **v1 では採用しない**。Scenario が sub-block delay を
  要求した時点で、segment-safe 宣言・I/O window 意味論・overhead 実測を含む独立 Slice として
  再検討する（棄却ではなく Deferred）。

### O3: Multi-pass whole-block iteration — **棄却**

region member を callback あたり P 回、block 全体に対して反復実行する方式。

* 各 pass が node 内部状態を `frames` 分進めるため、P pass は callback あたり P×frames の
  状態進行 = 実効 sample rate が P 倍になる — stateful processor の意味論を壊す。
* pass を「異なる segment に分ける」形に直すとそれは O2 であり、同一 block の反復は
  収束ソルバーに近い構造で D6-2 の精神に反する。`max_loop_passes` を消費する意味のある
  pass は O2 の segment pass のみ。

### O4: Transport span 細分化（transport_schedule の span 分割を feedback boundary に拡張）— **v1 棄却**

`ruviform-media-core::transport_schedule` の logical span / `CallPartition` 機構で callback を
細分化し、feedback boundary を span 境界に合わせる方式。

* span は musical/transport 時間の区切り（tempo map・event 位置）であり、delay quantum の
  必要性とは別の関心事。graph runtime の scheduling quantum を transport 意味論に結び付けると
  2 つの関心事を混同し、uniform な segment 分割より複雑になる。
* 実装上も O2 と同じ segment-safe 契約・I/O window を要求するため、v1 の障害を取り除かない。
* O2 が将来採用される場合でも、細分化の駆動は compile 時固定の uniform segment で十分 —
  span 整合は必要になった時点の refinement であり、独立した mode ではない。

### O5: sub-block quanta の block 倍丸め（silent quantization）— **棄却**

`quanta < max_frames` の closing edge を compile 時に block 倍へ切り上げる方式。

* 宣言 delay と実効 delay が乖離する — 「書いた delay と違う音が出る」を契約で許すことになり、
  honesty rules（D10-5: 推定値・黙った許可で埋めない）に反する。consumer が宣言値と実効値の
  差を知る術がないままでは正直な契約と言えない。

### O6: consumer-materialize 時の stale slot feed — **棄却**

closing edge の ring を consumer の materialize 時点で producer の **前 callback** slot
（`stamp == seq-1`）から feed する方式。producer が consumer より後に走るため現 callback
出力は存在せず、前 callback 分で代用する発想。

* ring に流入する stream が「producer 出力を 1 callback 分遅らせたもの」になり、実効 delay は
  `quanta + 前 callback の frames` — **callback 長が可変だと実効 delay が変動**する。
  delay 効果（echo・comb）の位相が callback ごとに揺らぐ artifact を生む。
* 宣言 delay と実効 delay の恒常的乖離も honesty rules に反する。post-producer feed（O1）は
  同じコスト構造で実効 delay を厳密に `quanta` に一致させられるため、そちらを採る。

## Decision

### D1: 採用 mode は **block 量子化 bounded scheduling（O1）**

admissible feedback SCC は `ScheduleRegion`（cyclic 領域 — multi-member、または self-edge を
持つ singleton）として、callback ごとに `node_order()` の intra-region order で member を
**1 pass・1 segment** 実行する。`max_loop_passes` / `max_segments` は本 mode では構造的に 1
— これらの
`FeedbackResourceBudget` field は sub-block mode（O2）の bound 語彙として温存し、v1 では
消費側が 1 を要求するだけの自明な bound として扱う（assessor の消費実装は execution slice）。

### D2: edge の実行分類は **schedule 位置**で決める

`Explicit` edge は `node_order()` 上の producer/consumer 位置で 2 種に分かれる:

| 分類 | 条件 | delay 要件 | 実行機構 |
| --- | --- | --- | --- |
| forward edge | `pos(from.node) < pos(to.node)`（self-loop 以外で常に成立: DAG edge・inter-region edge・region 内 forward edge） | `quanta >= 1`（sub-block 可） | 既存 `DelayLine::process_add` 系の inline-feed delay line — producer 現出力を consumer materialize で流し込み、正確に `quanta` frames 遅延 |
| closing edge（feedback-closing） | `pos(from.node) >= pos(to.node)`（self-loop を含む — consumer materialize 時に producer 現出力が存在しない edge。region 内にのみ存在し得る） | **`quanta >= max_frames`（frames 換算、Audio では恒等）** | 専用 feedback ring — producer `process` 直後に現出力を feed（post-producer feed）、consumer materialize は履歴 read のみ。実効 delay = 宣言 `quanta` に厳密一致 |

closing edge の判定は `ValidatedGraph` の `node_order()` 位置比較のみで決定的に計算でき、
`feedback_sccs()` の SCC 記録とは独立の schedule 事実である（SCC 内の forward `Explicit`
edge は closing ではない — intra-region order が Zero edge で駆動されるため、Explicit edge が
forward に並ぶことはあり得る）。PDC delay line とは別 class の bounded state として compile
する（設計 D7: feedback delay ≠ PDC delay — 混算しない）。

### D3: scheduling quantum 未満の closing delay は **defined failure**

`quanta < max_frames` の closing edge を持つ plan は実行不能 — `LoopAssessor` の verdict は
`LoopAssessment::Unsupported { reason: "feedback delay below the block scheduling quantum" }`
系の defined failure とする（`Unsupported.reason` は `&'static str` のため型追加は不要。
variant 名・reason 文字列の最終形は implementation slice で確定）。consumer の remedy は
「delay を block 以上に redesign する」「sub-block mode（O2）の着地を待つ」「loop を採用
しない」のいずれかであり、RequiresUserDecision（安全性の未決）ではなく capability 不足の
`Unsupported` が正直な分類である。compile path が開く際は assessor と同一規則を compile 側でも
強制する（defense in depth — 同一規則の authoritative 実装は 1 箇所）。

### D4: cost model を closed-form で固定し、budget 数値は据え置く

block mode の per-callback 仕事量は plan 定数で上界が付く:

```
region pass cost ≈ |members| × node_marginal(frames, channels) + |internal explicit edges| × ring_cost(frames, channels)
node_marginal  ≈ 21ns + 0.067ns × frames × channels  （Slice 5 実測の chain marginal、DAG node と同一 — stereo fixture、変動項は channel-sample 比例）
ring_cost      ≈ 6.95ns × frames × channels          （Slice 5 実測の process_add、深度非依存）
merge/scratch  ≈ fan-in marginal 72–192ns/branch/callback（Slice 5 実測の stereo fixture、fan-in がある場合）
```

係数は全て Slice 5 の実測値（i9-9900K / Win11 / rustc 1.99.1）を引用したものであり、本 ADR は
新規計測を行っていない。**budget の具体数値（`FeedbackResourceBudget` の各 field の推奨値、
RT 割合の上限等）は依然未決・要実測** — Scenario の delay 粒度・CPU budget・対象 hardware が
確定した後の PoC/Benchmark で決める。Deferred 表の「CPU/Buffer/Latency 予算の数値」行は
「モデルは closed-form・係数は実測済み・値は未決」に更新する。

### D5: Deferred 項目の引き継ぎを明確化する

本決定で確定したもの・据え置くものを以下に固定する:

* **確定**: v1 mode = block 量子化、closing edge は `quanta >= max_frames`、forward edge は
  任意 `quanta >= 1`、Audio quanta = frames 恒等、post-producer feed の ring 構成、
  pass=segment=1、PDC との state class 分離。
* **据え置き（Deferred のまま）**: sub-block mode（O2 — segment-safe 契約・I/O window・
overhead 実測が前提）、budget 数値、gain 合成則の正式形、`LoopLatency` 合成・宣言 channel、
  epoch/plan-swap carry-over 既定、Offline exact vs RT 境界、Control/TimedEvent quantum 結合、
  ClockContext capability 組込み。
* **execution path は閉じたまま**: 本 ADR は mode の決定と契約上の帰結のみを記録し、
  `Compiler` の `UnsupportedEdgeDelay` 拒否・`LoopAssessor` verdict 規則・compile/runtime 経路は
  一切変更しない。実装は次 Slice 以降。

## Consequences

* Issue #316 の「採用 Scheduling 方式」「Audio feedback の最小 delay 粒度」の 2 つの Deferred
  行が決定可能になった — v1 は block 整列（min delay = `max_frames`）、sub-block は O2 の
  契約拡張を前提とする将来 mode。設計文書の Deferred 表を本決定に合わせて更新済み。
* feedback-closing edge の delay 誠実性は「宣言 quanta = 実効 delay（厳密）」— post-producer
  feed により callback 可変長の影響を受けない。forward edge は `process_add` の既存機構で
  sample 精度の delay をそのまま使えるため、DAG `Explicit` edge（echo send・delay 補償）の
  表現力は block mode の制約を受けない。
* `FeedbackResourceBudget` の `max_loop_passes`/`max_segments` は v1 で自明な bound（=1）
  となり、sub-block mode のための語彙としてのみ意味を持つ — field の削除・再定義はしない
  （additive 維持）。
* 実装 Slice の作業が明確化された: (1) assessor/compile への scheduling-quantum gate
  （`Unsupported` verdict — 型追加不要）、(2) `CompiledPlan`/`LoopReport` への loop 情報
  格納と feedback ring の arena 配置（PDC delay line とは別 class）、(3) post-producer feed
  と consumer read の RT 実行意味論、(4) capability gate を通る形での compile path 開放、
  (5) 汎用 Test Node と独立 Oracle 検証。
* Synvelis CTL-F02（#124 delayed feedback routing）が sub-block delay を要求する場合、
  O2 の契約拡張 Slice が先行条件になる — Consumer 需要が具体化した時点で segment-safe
  宣言・I/O window・overhead 実測の設計に入る。現時点でその需要は未確認であり、v1 の
  block 粒度で要件を満たせるかは Consumer 側の Scenario 確定待ち。

## Leftover（次 Slice 以降）

1. **assessor の scheduling-quantum gate** — closing edge `quanta < max_frames` を
   `LoopAssessment::Unsupported` へ写す規則の実装（`node_order()` 位置比較・self-loop 扱い・
   forward edge の任意 quanta 維持）。compile 統合判断（`LoopAssessor` を compile が呼ぶ形か、
   同一規則の別実装か）はこの Slice で行う。→ **Slice 7 で実装済み**（design doc Slice 7
   実施記録参照）: `EdgeScheduleClass`/`edge_schedule_class` を `ruviform-graph` に追加し
   `LoopAssessor` が SCC の schedule region 全域へ適用。compile 統合の判断は「開放 Slice で
   `Compiler` が同一 classifier + 同一閾値を plan 全域の `Explicit` edge へ適用」—
   `LoopAssessor` を compile から呼ぶ形は取らない（Leftover 4 で実施）。
2. **feedback delay line 実行意味論** — post-producer feed の feed 点（producer `process`
   完了直後・output `mark_written` 後）、consumer materialize での履歴 read（write head を
   進めない read-only 経路）、ring capacity = `quanta + max_frames`、channel map との合成、
   warm-up/epoch/plan-swap 時の reset 規則。PDC `DelayLine` との共有可否は実装 Slice で判断
   （契約上は別 class の bounded state — D7）。→ **Slice 8 で契約側を固定**（design doc
   Slice 8 実施記録参照）: `FeedbackRingSpec` が connection/input/channels/`delay_frames`/
   `capacity_frames` と feed・read・capacity・channel map・warm-up reset の実行契約を
   非 RT plan metadata として規定し、`FeedbackRingSpec::closing` が `Closing` `Explicit`
   Audio edge 毎に導出する。RT 機構（feed 点・履歴 read・arena 配置・reset 実装）と
   `FeedbackPlan` の充填は execution path 開放 Slice で実施。
3. **`CompiledPlan`/`PreparedPlan`/`LoopReport` への格納** — plan が loop verdict・ring spec・
   region schedule を持つ additive な形。publish/rollback は既存 `GraphRuntime` 機構のまま。
   → **Slice 8 で格納形を実装済み**: `PreparedPlan::feedback: FeedbackPlan`
   （`reports` = `Stable` SCC の `LoopReport` を `feedback_sccs()` 順、`rings` =
   closing-edge `FeedbackRingSpec` を connection 宣言順）。execution path 閉鎖中は常に
   `Default` — admissible SCC は `Explicit` edge を必須とし compile が全 non-zero edge を
   拒否するため到達不能。充填は開放 Slice で `LoopAssessor` verdict +
   `FeedbackRingSpec::closing` により行う。
4. **execution path の開放** — `Stable` 評価された Audio SCC のみ compile を通し、
   `RequiresUserDecision`/`Unsupported`/`ResourceBudgetExceeded` は defined failure のまま
   publish しない。capability gate（`FeedbackCapabilities` + `feedback_contract`）を通る
   形でのみ開き、default-deny の現行挙動は不変。
5. **Test Node と独立 Oracle** — 決定的 DSP/Routing Scenario（FB-A〜FB-E）を executable な
   test node で構成し、delay honesty（宣言 quanta = 実効 delay）・bounded work・determinism・
   warm-up を独立 oracle で検証する。sub-block closing delay の負例（`Unsupported`）も含む。
6. **sub-block mode（O2）の前提調査** — Synvelis または RF 自身の Scenario が sub-block
   delay を要求した時点で、segment-safe processor 契約・sub-block I/O window 意味論・
   segment overhead の実測 PoC を設計する。それまでは着手しない。
7. **budget 数値の確定** — Scenario の delay 粒度・CPU budget・対象 hardware 確定後、
   `FeedbackResourceBudget` の推奨値と RT 割合上限を PoC/Benchmark で策定する
   （係数は Slice 5 の実測値を再利用）。
