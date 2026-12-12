---
id: "DESIGN-Rf318ControlDeliveryPoc01"
type: "design"
status: "draft"
lifecycle: "draft"
title: "Issue #318 Audio-rate Control Delivery — 検証 Scenario・予算項目定義と Param Ramp / Event Chunks / Per-sample Buffer PoC/Benchmark 計測報告"
created: "2026-12-11"
updated: "2026-12-12"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/318"
  references:
    - "docs/designs/issue-318-audio-rate-control-delivery-design.md"
    - "docs/designs/rf1200-scheduled-control-contract.md"
    - "docs/designs/issue-186-param-control-events-detailed.md"
    - "docs/adr/realtime-contract-and-verification-policy.md"
    - "docs/adr/offline-determinism-scope.md"
metadata:
  issue: 318
---

# Issue #318 Audio-rate Control Delivery — Scenario/予算定義と PoC/Benchmark 計測報告

## Context

改訂後 Issue #318 本文の最初の実作業 Slice。先行する契約設計
（`issue-318-audio-rate-control-delivery-design.md`、PR #1271）で固定した
D1–D8 に対し、本書は以下を定義・計測する:

1. RF 内 Test DSP/Test Plugin で検証する Scenario の定義と、Frame
   offset / Clock Epoch / CPU / Memory / RT / Latency / Jitter /
   Offline 精度の予算項目。
2. Param Ramp / Event Chunks / Per-sample Buffer の 3 方式の
   PoC/Benchmark 比較 — 型・ABI・Rate Conversion・Smoothing・
   Quantization の選択肢を予算データ付きで整理する（wire 表現の
   最終選択は後続 ADR Slice が行う。本書は判断材料であり決定では
   ない）。
3. `Capability{sample_accuracy, max_rate, framebase, latency,
   precision, resource_budget, supported_domains}` 契約骨格の
   既存契約への additive 接続 — plugin-core の型骨格と bridge の
   交渉 skeleton を実装済み（§6）。

計測物: `ruviform-audio-plugin-bridge` の `#[doc(hidden)]
pub mod control_delivery_poc`（`observability_poc`/`simd_poc` と
同じ containment 形状の計測 scaffolding）と
`benches/control_delivery_poc.rs`（criterion 0.8.2、
`harness = false`）。生ログは `evidence/rf318/` に保存。

## Scenario 定義

制御対象は「テストプラグインが持つ複数の自動化 param を audio-rate
で変調する」代表形。理想関数は stream ごとの三角波 —
`value_lo → value_hi → value_lo` を `period_frames` で往復する
2 本の `ControlInterpolation::Linear` segment 列に等価
（`ControlStreamSegment` 契約の segment 表現にそのまま対応）。
stream 間は `phase_step_frames` で位相をずらし、per-sample の
アクセスパターンが stream 間で異なるようにする。評価は全て
決定的（同一 segment + 同一評価 mode → 同一値列、設計 D7/D8）。

| Scenario | sample_rate | block_frames | streams | period_frames | chunk stride | 値域 | 状態 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| SCN-A（計測済み） | 48 kHz | 512 | 4 | 8 192（≈170 ms、segment 4 096 f） | 8 / 32 / 128 / 512 を sweep | [0.2, 0.8] | `ControlDeliveryScenario::RF_TEST_48K_512`、本書 §3 の計測対象 |
| SCN-B（計測済み） | 48 kHz | 128（`min_frames` 側の小 block） | 2 | 8 192 | 32 | [0.2, 0.8] | `ControlDeliveryScenario::RF_TEST_48K_128`（`phase_step = period/streams` の even-spread 則）— §3b の計測対象 |
| SCN-C（計測済み） | 48 kHz | 512 | 16 | 8 192 | 32 | [0.2, 0.8] | `ControlDeliveryScenario::RF_TEST_48K_512_S16`（同 even-spread 則）— §3b の計測対象 |
| SCN-D（計測済み） | —（offline render） | 512 | 4 | 8 192 | — | [0.2, 0.8] | D7 の別評価 mode — `SegmentLawDelivery` が authored `ControlShape` を `law_value` で宣言精度評価。§3b で consume コストと精度を計測 |

SCN-A を一次計測対象に選んだ根拠: 512 frame は bridge の
scheduled-control テストが使う `max_frames` 代表値、4 stream は
「数 param の同時オートメーション」程度の現実的な小規模、8192 f
period は最速 segment slope `(0.8−0.2)/4096 ≈ 1.46e-4`/frame を与え、
chunk hold の staircase 誤差が stride 選択で明確に分離できる。

## 予算項目（Issue 指定の 8 項目）

SCN-A に対する予算枠と、本 Slice の実測・導出値。数値の性質
（実測/導出/未計測）を各行に明記し、未計測を実測と偽らない。

| 項目 | 予算（要件） | 実測・導出値 | 状態 |
| --- | --- | --- | --- |
| Frame offset | block 内 `u32` offset の既存語彙を再利用。sub-frame 位置は `AudioRateStream` class のみが名乗れる | 全方式とも配送は block 境界に整合（transport latency 0）。chunk event の offset 自体は grid 上の正確な絶対位置だが、値は直前 grid 点のものを hold するため理想値に対し ≤ stride frames 分 stale（信号ドメイン）、ramp/buffer は per-sample 正確 | 導出（PoC の離散化則から） |
| Clock Epoch | `PlanGeneration`/`ClockEpochId`/`frame_base` の既存 stale 規則をそのまま適用。audio-rate 専用の並行語彙を作らない | PoC は解決済み `EngineFrame` 領域の絶対 frame index で駆動 — epoch/世代 binding は契約層（`ControlStreamSegment.plan_generation`）の責務であり PoC 計測対象外 | 契約固定済み・実行時検証は次 Slice（実 ABI lane） |
| CPU | RT block 予算に対し十分小さいこと。目安: block 周期（48 kHz/512 f = 10.67 ms）の 1% 未満 | produce+consume 合計/block: ramp ≈1.74 µs、chunks stride32 ≈2.97 µs、chunks stride512 ≈0.96 µs、buffer ≈7.36 µs — 最大でも周期の 0.07% | 実測（i9-9900K、criterion、1 run — オーダー根拠として扱う） |
| Memory | 1 block あたりの wire 値と resident state を `size_of`×個数で算出 | transient wire/block: ramp 64 B（descriptor 2 個×32 B）、chunks stride32 3 072 B（Event 64 個×48 B）、buffer 16 384 B（2 048 値×8 B）。resident: ramp 128 B、chunks ≤12.5 KB（stride8）、buffer 0（transient が本体） | 導出（厳密値、`size_of` 実測） |
| RT | noalloc/no blocking・bounded scratch・activation 時前倒し確保（D6） | consume/produce 経路は slice のみ・alloc なし — `tests/control_delivery_poc.rs` の `rt_` no-alloc lane で `assert_no_alloc` 実測 Pass。容量は構築時に `BlockContract::max_frames`×stream 数で sizing | 実測（no-alloc lane）+ 契約 |
| Latency | 追加 transport latency 0（全方式 block 整合）。chunk の「値の古さ」は ≤ stride frames（信号ドメイン、輸送遅延ではない） | 全方式 0 frame の追加遅延。chunk の effective value latency ≤ stride（hold 則） | 導出 |
| Jitter | 時間的 jitter は配送が block 整合のため 0。値ドメインの staircase は `slope×stride` で有界。event 数の block 間分散 ≤ 1（grid 整列由来） | criterion の CI 半値幅 ≈1–3%、outlier は mild/severe 共に既知の bench ノイズ域。event 数分散は `chunk_count` の定義から ±1 に有界 | 実測（criterion 分布）+ 導出（有界分散） |
| Offline 精度 | 同一 segment + 同一評価 mode → 同一値列（D7）。offline は authored shape の宣言精度評価を選択肢に持てる | ramp: 理想関数との max abs error < 1e-12（test 界、実質厳密）。buffer: 0（oracle 値を verbatim 配送）。chunks: `slope×stride` の解析上界内で staircase（stride8 ≈1.2e-3、stride32 ≈4.7e-3、stride128 ≈1.9e-2、stride512 ≈7.5e-2） | 実測（unit test で決定的検証） |

## PoC/Benchmark 結果

環境・生データ: `evidence/rf318/control_delivery_poc-bench-2026-12-11.txt`
（Windows 11 x64、i9-9900K、rustc 1.99.1、criterion 0.8.2、
`sample_size=20`、各 cell は 64 block/iter）。以下は iter 時間を
64 で割った **per-block** 換算（produce = consumer 側、
consume = plugin 側）。

| cell | iter 時間 | per-block |
| --- | --- | --- |
| `param_ramp/produce` | 2.47 µs | **38.5 ns** |
| `param_ramp/consume` | 109.2 µs | **1.71 µs** |
| `event_chunks/produce/stride_8` | 78.6 µs | 1.23 µs |
| `event_chunks/consume/stride_8` | 183.3 µs | 2.86 µs |
| `event_chunks/produce/stride_32` | 20.6 µs | 322 ns |
| `event_chunks/consume/stride_32` | 169.3 µs | 2.65 µs |
| `event_chunks/produce/stride_128` | 6.12 µs | 95.6 ns |
| `event_chunks/consume/stride_128` | 151.4 µs | 2.37 µs |
| `event_chunks/produce/stride_512` | 2.51 µs | 39.2 ns |
| `event_chunks/consume/stride_512` | 58.9 µs | **0.92 µs** |
| `per_sample_buffer/produce` | 460.3 µs | **7.19 µs** |
| `per_sample_buffer/consume` | 11.0 µs | **171 ns** |
| `reference/ideal_eval` | 722.7 µs/iter（2048 elem/block 換算 ≈11.3 µs/block） | — |

読み取り:

- **consume 側の per-sample ループが支配的**。buffer consume
  （単純 copy）は 171 ns/block と最速だが、ramp の per-sample
  segment 評価（fma+境界判定）は 1.71 µs、chunk の zero-order
  hold は event 密度に応じ 0.92–2.86 µs。dense chunk（stride8）は
  ramp より遅い — event 走査の branch コストが線形評価を上回る。
- **produce 側は event/値の個数にほぼ線形**。ramp produce は
  boundary 走査のみで 38.5 ns（ほぼゼロ）だが、descriptor が
  実際に出る block では量は増える（本 scenario では block あたり
  高々 stream 数個、計測 block 0 では 2 個）。
  buffer produce は oracle（`ideal` = 剰余演算を含む保守的評価）
  を per-sample で回すため 7.19 µs — 実装では segment 則の直接
  評価（≈ ramp consume の 0.83 ns/sample-stream）に置き換わるため
  上限寄りの値として読むこと。
- **合計 CPU は全方式とも block 周期の 0.07% 以下** — この規模では
  CPU は方式選択の決定打にならず、wire bytes・精度・ABI 複雑度が
  優位を決める。

## SCN-B/C/D・f32 wire・segment-law 計測（2026-12-12 run）

環境・生データ: `evidence/rf318/control_delivery_poc-bench-2026-12-12.txt`
（同一環境: Windows 11 x64、i9-9900K、rustc 1.99.1、criterion 0.8.2、
`sample_size=20`、各 cell は 64 block/iter）。bench は scenario を
`BenchmarkId` パラメータ化し、`segment_law`（SCN-D の宣言精度評価
mode）と `per_sample_buffer_f32`（f32 wire 変種）を追加した。
iter 時間を 64 で割った per-block 換算。

### wire bytes / resident（解析値、全 scenario）

| scenario | block×streams | ramp transient/resident | chunks/32 transient/resident | buf64 transient | buf32 transient | segment_law transient/resident |
| --- | --- | --- | --- | --- | --- | --- |
| SCN-A | 512×4 | 64 B / 128 B | 3 072 B / 3 296 B | 16 384 B | 8 192 B | 64 B / 128 B |
| SCN-B | 128×2 | 64 B / 64 B | 384 B / 496 B | 2 048 B | 1 024 B | 64 B / 96 B |
| SCN-C | 512×16 | 64 B / 512 B | 12 288 B / 13 184 B | 65 536 B | 32 768 B | 64 B / 320 B |

- f32 wire は buf64 のちょうど半分（全 scenario で確認）。
- segment_law の transient は ramp と同一（同じ segment-plan
  descriptor を ship）。resident は `LawCursor`（16 B）×streams
  + 共有 `ControlShape`×2（64 B）— per-stream cursor は ramp の
  `RampCursor`（32 B）の半分だが shape 固定費を含むため、stream
  数の少ない scenario では ramp より大きく、多いほど小さくなる
  （scn_b 96 B > ramp 64 B、scn_c 320 B < ramp 512 B、scn_a は
  同値 128 B）。

### per-block 時間（iter/64、中央値）

| cell | SCN-A | SCN-B | SCN-C |
| --- | --- | --- | --- |
| param_ramp produce / consume | 37.5 ns / 1.70 µs | 24.7 ns / 199 ns | 142 ns / 6.80 µs |
| event_chunks stride_8 prod / cons | 1.53 µs / 2.28 µs | 180 ns / 257 ns | 9.46 µs / 13.65 µs |
| event_chunks stride_32 prod / cons | 346 ns / 1.70 µs | 78.8 ns / 253 ns | 1.97 µs / 6.81 µs |
| event_chunks stride_128 prod / cons | 97.4 ns / 1.56 µs | 28.7 ns / 115 ns | 355 ns / 6.32 µs |
| event_chunks stride_512 prod / cons | 41.0 ns / 0.73 µs | 13.9 ns / 190 ns | 105 ns / 3.06 µs |
| per_sample_buf64 prod / cons | 7.84 µs / 207 ns | 912 ns / 21.9 ns | 28.8 µs / 1.19 µs |
| per_sample_buf32 prod / cons | 8.59 µs / 259 ns | 1.07 µs / 34.1 ns | 34.2 µs / 1.45 µs |
| segment_law prod / cons | 37.6 ns / 2.92 µs | 16.8 ns / 398 ns | 142 ns / 11.66 µs |
| reference ideal_eval（block 換算） | 11.4 µs | 1.42 µs | 44.9 µs |

### 読み取り

- **SCN-B（小 block）**: consume の per-sample コストは SCN-A と
  ほぼ同率（ramp ≈0.8 ns/sample-stream）だが、block あたりの絶対
  時間はサンプル数に比例して縮む。per-block 固定費（produce の
  boundary 走査・cursor 初期化）が相対的に重くなる分、stride_512
  のような疎 grid では produce が 13.9 ns/block と最小になる。
  block 周期（128 f = 2.67 ms、0.04% ≈ 1.07 µs）に対し、consume
  全経路と f64 wire の produce は閾値内に収まる。f32 buffer
  produce（≈1.07 µs/block ≈0.040%）と oracle reference
  （≈1.42 µs/block ≈0.053%）は境界上〜微超過だが、1% 予算を
  大きく下回る。
- **SCN-C（16 stream）**: ほぼ線列スケーリングを確認。buffer の
  wire は 64 KB/block（SCN-A の ×4、予測通り）。consume は全方式
  stream 数に比例（ramp 6.80 µs、chunks stride32 6.81 µs）。
  最悪ケースの buffer produce 28.8 µs/block でも 10.67 ms 周期の
  0.27% — 1% 予算内。
- **SCN-D / segment_law**: authored `ControlShape` の
  `law_value(progress)` per-sample 評価は **≈1.4–1.5 ns/sample-
  stream**（SCN-A 1.42、SCN-B 1.55、SCN-C 1.42）で、ramp の
  incremental 則（≈0.8）より約 1.8 倍、oracle `ideal` 評価
  （≈5.6 ns/sample-stream）より約 4 倍安い。宣言精度経路は offline
  でも十分軽量かつ deterministic（unit test で ideal との
  max abs error < 1e-12、seek 再充填も一致を確認）。
- **consumer 生成則の直接評価コスト**: `segment_law` consume の
  per-sample 則評価（≈1.4 ns/sample-stream）が、buffer produce が
  使う oracle `ideal`（≈5.6 ns/sample-stream、上限寄り）の直接
  評価版に相当する — 実装の segment 則直接評価は oracle 比で
  約 4 倍安く、SCN-A buffer produce の 7.84 µs は直接評価なら
  ≈2.9 µs 規模に下がる見込み（ramp incremental なら ≈1.7 µs）。
- **f32 wire**: wire bytes は正確に半減するが、consume は f64 copy
  （memcpy 相当）より element-wise widen で **僅かに遅い**
  （SCN-A 259 vs 207 ns、SCN-C 1.45 vs 1.19 µs）。produce も
  `as f32` narrowing 分だけ同等〜微増。精度は f32 量子化で
  <1e-6（unit test、chunk staircase 4.7e-3 より遥かに小さい）。
  buffer は既に最悪 wire 候補なので f32 化は順位を変えない —
  「wire bytes 半減 vsわずかな consume 増と f32 精度」のトレード
  として記録するに留める。

## 選択肢の整理（型・ABI・Rate Conversion・Smoothing・Quantization）

wire 表現の最終選択は
[`docs/adr/issue-318-audio-rate-control-chunk-wire.md`](../adr/issue-318-audio-rate-control-chunk-wire.md)
で確定した（**Event Chunks** を V1 canonical wire とし、Param Ramp /
Per-sample Buffer は cooperative backend 向けの非 canonical 代替）。
以下は計測データを踏まえた選択肢の構造化であり、決定の記録は ADR
側にある。

- **型（contract 面）**: plugin-core に `ControlDeliveryClass` /
  `ControlRateDomain` / `ControlInterpolation` / `ControlShape` /
  `ParamQuantization` / `ControlStreamSegment`、bridge に
  `ControlDeliveryCapability` / `ControlDeliveryRequest` /
  `ControlDeliveryVerdict` / `ControlDegradationPolicy` /
  `ControlConsent` / `DomainSupport` / `RateBudget` /
  `ControlResourceBudget` / `ErrorBudget` を additive 実装済み
  （§6）。wire 表現に依らない契約面は確定済み。
- **ABI**: Event Chunks は既存 `Event`/`EventKind::ParamValue`/
  `EventList` の wire 型をそのまま使え、新規 wire 型ゼロ
  （stride32 で 3 KB/block・48 B/event）。Param Ramp は
  descriptor 型（本 PoC の `PocRampDescriptor` 相当、32 B）と
  plugin 側の segment 評価状態の新規 ABI が要る。Per-sample
  Buffer は最も単純な型だが 16 KB/block の dense 転送路が要り、
  plugin 標準側に対応する primitive がない（CLAP/VST3 とも
  param/event 系のみで audio-rate param buffer の標準 ABI は
  存在しない — adapter 独自拡張になる）。
- **Rate Conversion**: chunk grid は絶対 frame 上の宣言 control
  tick（`DeclaredControlTick` domain の候補）で、`TransportFrame`
  への換算は有理数 `MediaTime`/`TimeBase` 経路のみ（f64 seconds
  中間表現は禁止、rf#1225 と同規則）。`AudioSample` domain の
  per-sample 評価と `BlockContract` 分割の整合は未計測のまま
  Deferred に残す。
- **Smoothing**: 則は segment の `ControlInterpolation` が唯一の
  権威（D4）。本 PoC は `Linear` の評価コストを実測
  （≈0.83 ns/sample-stream、ramp consume）；`Step` はより安価。
  plugin 側の silent smoothing・則の近似は禁止のまま。
- **Quantization**: `ParamQuantization` は報告値であり推測値では
  ない（D4）。本 PoC は非量子化 f64 のみ計測。stepped param への
  適用は consumer 側の事前量子化（既存 `STEPPED` 経路）か typed
  rejection。backend 報告経路（VST3 `stepCount`/CLAP enum の
  adapter surfacing）は slice8 で実装済み — `ParamInfoOwned` の
  `quantization` field + snapshot wire v18（後述の残項目欄参照）。

データが示唆する方向（ADR への入力であり決定ではない）:
Event Chunks は既存 ABI を再利用しつつ stride で精度/コストを
連続調整でき、stride512（block-rate）は現行 `TimedEvent` 経路の
等価 baseline として機能する。Param Ramp は wire 最小・精度
最高だが plugin 側評価契約の新設が要る。Per-sample Buffer は
plugin が評価できない場合の最終手段で、現規模では wire/CPU とも
最悪 — ただし CPU 余裕は大きく、plugin 側実装コストを含めた
総合判断は ADR 領分。

## Capability 接続の実装状況（本 Slice 分）

- `ruviform-plugin-core::control_delivery`: D2–D4 の契約型骨格
  （`ControlDeliveryClass`/`ControlRateDomain`/`ControlInterpolation`/
  `ControlShape`/`ParamQuantization`/`ControlStreamSegment`）と
  `ParamWriteMeans::AudioRateStream` の additive variant。
  `check_param_write` は flags 判定のみで `TimedEvent` と同一
  扱い — precision floor は capability 合成側の責務。
- `ruviform-audio-plugin-bridge::control_delivery`:
  `control_delivery_capability_for(backend)` が全 backend で
  `audio_rate_delivery: Unsupported`・数値項目 `None`/0 の
  誠実な行を返し、`frame_accurate_events` は既存
  `param_event_precision` 行を参照（再宣言しない）。
  `evaluate_control_delivery` が `FailStop` / 明示 consent 降格
  （`DowngradeSet` + `ErrorBudget`）を含む typed verdict を返す。
- 検証: 両 crate の unit test（matrix の誠実さ・降格・domain/
  rate/latency/budget 拒否・BlockRate baseline）と PoC の
  `rt_` no-alloc lane が Pass。`AdapterCapability` 既存行・
  `EventList`/`Event`/`ParamValue` wire 形状は不変。

## 未決・次 Slice（Issue コメントで記録する残件）

- ~~wire 表現の最終選択と型/ABI 確定~~ —
  `docs/adr/issue-318-audio-rate-control-chunk-wire.md` で確定。
  plugin-core に `ControlChunkGrid`/`ResolvedControlSegment`/
  `resolve_control_segments`/`materialize_control_chunks`/
  `ControlShape::law_value`/`ParamQuantization::apply` の契約骨格を
  additive 実装済み（絶対 frame-tick grid・`TransportFrame` domain・
  Step/Linear 則・`Stepped` 量子化・counter 完備・no-alloc lane 付き）。
  配送 class は `ControlChunkGrid::delivered_class()` が stride で
  帰属する — stride 1（per-sample）のみ `AudioRateStream`、それ以外は
  `FrameAccurateEvent`（D5 の consented degradation image）。
  実装 slice が行う残り: plan/consumer 側での segment 生成、
  `build_call_event_list` への chunk 結線、per-sample grid の
  capability 認定。契約層の plan 側生成物 `ControlChunkPlan`
  （`frame_base` + grid + frozen segment 列、`ControlStreamSegment`
  の位置不変条件を build 時に `ControlChunkPlanError` で強制）と
  per-call 合成 `materialize_control_chunk_call`（resolve →
  priming → chunks を契約順で実行）を additive 実装済み。
  bridge/consumer 側の install・run_call 結線は本 slice で実装済み:
  `NodeControl::InstallChunkPlan`（`install_chunk_plan` は
  `frame_base` 一致・segment 数 ≤ `CHUNK_PLAN_MAX_SEGMENTS`(32)・
  `call_scratch_bounds(contract.max_frames).chunks` ≤
  `CHUNK_MAX_EVENTS_PER_CALL`(4096) を queue 投入前に非 RT 検査し、
  `InstallChunkPlanError` の typed reject を返す。capability class
  の認定は行わない unstamped install で、`evaluate_control_delivery`
  は consumer 責務のまま）、`ChunkPlanVault`（`PlanVault` と同じ
  hold-forever `Arc` 規則・`CHUNK_PLAN_VAULT_CAPACITY`(64) 上限、
  溢れは `NodeReport::ChunkPlanVaultExceeded` + counter の defined
  reject で直前 plan が配送を継続）、node 所有 scratch
  （`resolved`/`priming` 各 32 slot・`chunks` 4096 slot を attach
  時に確保、D6 の activation 時事前確保どおり RT で成長しない）、
  `run_call` での materialize（`Playing` gate は
  `event_engine_frame`/`span_event_window` と同一 — 停止位置で
  held chunk を毎 call 再送出しない。`call_start_tick` は
  `position_at_offset` の frame-base tick）、merge source 順は
  `[evict, release, chase, gated_plan, priming, chunks, live]`
  （`MAX_MERGE_SOURCES=8` の制約から chunk plan は同時 1 本 —
  5 既存 + priming + chunks = 7 source。priming→chunks は
  `merge_sources()` 契約順、live は従来どおり最後勝ち）。
  `merge_capacity` を union bound に拡張し report surface は
  `chunk_*` counter 11 系統 + `ChunkCallRejected` report。
- ~~per-sample grid の capability 認定~~ — `certify_chunk_delivery`
  （bridge `control_delivery`、additive）で実装済み。宣言 grid の
  mechanism class（`ControlChunkGrid::delivered_class` — stride 1
  → `AudioRateStream`、粗い stride → `FrameAccurateEvent`）を
  `ControlDeliveryCapability` 行の honesty level に結び付け、
  `ChunkDeliveryCertification{mechanism_class, level,
  claimable_class}` を返す。`level` は class 対応行
  （`audio_rate_delivery`/`frame_accurate_events`）の
  `CapabilityLevel`、`claimable_class` は
  `min(mechanism_class, supported_class())` — `Verified` で名乗れる
  精度の正直な上限（D8: 精度主張は Verified のみ）。ADR の class
  帰属規則「class label は宣言 grid と capability 認定から来る」
  の capability 認定側を consumer 向けに固定した。現行 backend では
  per-sample grid が `AudioRateStream` mechanism を運んでも
  `audio_rate_delivery` は `Unsupported` のため `claimable_class`
  は `FrameAccurateEvent`（L0/L1）/`BlockRate`（CLAP/VST3）に留まる
  — per-sample wire event は流れるが audio-rate class の `Verified`
  認定は依然実 ABI lane の実測待ち。`install_chunk_plan` は
  unstamped のまま（node は backend を知らず、認定は consumer 側
  責務 — `evaluate_control_delivery` の request 側交渉・
  `check_param_write_delivery` の write gate と対になる delivery 側
  の格付け）。
- ~~held-value priming（seek/loop/activation 直後の再充填）~~ —
  `materialize_control_chunk_priming`（plugin-core、additive）で
  契約層を実装済み。call 開始より厳密に前で materializable な
  被覆 segment が存在する最新の grid point（＝連続配送が最後に
  chunk を emit した点）を基準に、そこでの resolved-order
  last-materializable-wins の値を offset-0 `ParamValue` event と
  して target 毎に 1 件再充填する — 評価は
  `materialize_control_chunks` と共有の `materialized_value_at`
  経由なので、被覆 segment が materialize 不能でもその segment
  だけを skip し、連続配送が保持する値と bitwise 一致する。
  seek 等価 oracle（連続配送軌跡との per-frame 全値比較、grid
  非整列 call start・segment 境界・島の開始/終了またぎ・
  materializable/unmaterializable 被覆重なりを含む）を
  integration test で固定し、no-alloc lane にも追加済み。
  `materialize_control_chunk_call` + `ControlChunkCallDelivery::
  merge_sources` が priming→chunks の merge 順を構造的に固定し、
  実 `merge_call_events` 経由の seek 等価 oracle
  （`chunk_call_delivery_reproduces_seek_held_values`）で結線を
  検証済み。bridge 側の merge source 挿入も本 slice で実装済み —
  `run_call` が `[evict, release, chase, gated_plan, priming,
  chunks, live]` の 7 source を構成し、実 `PluginNode` 経由の
  integration test（`tests/control_chunk_delivery.rs`）で
  grid event 配送・Playing gate・stale generation 計数・seek 後の
  offset-0 priming・install typed reject・vault overflow・plan
  置換を固定した。
- 実 ABI Test Plugin（`ruviform-plugin-test-clap`/`vst3`）への
  scenario 結線と決定的 fixture + real-ABI 検証 — capability 行が
  `Verified` になれるのは実測後のみ（D8）。
- `max_rate`/`latency_frames`/`resource_budget` の backend 別実測値
  — 現状は全て `None`/0 の誠実な未報告。
- ~~f32 wire 表現の計測~~ — §3b で計測済み。wire bytes は正確に
  半減するが consume は element-wise widen で微増、精度は f32
  量子化 <1e-6。buffer が既に最悪 wire 候補のため順位不変の
  トレードとして記録。
- `AudioSample` domain と `BlockContract`/`CallPartition` の整合規則。
- ~~quantization 報告の adapter surfacing（VST3 `stepCount`/CLAP
  enum/values）~~ — post-attach snapshot row の `ParamInfoOwned` に
  `quantization: Option<ParamQuantization>` を追加（静的 `ParamInfo`
  表は API 互換のため field を持たず、`From` fallback は `None` を
  報告）。VST3 は `stepCount`（interval 数 → `steps = stepCount + 1`
  levels）と `kIsList`（→ `Enumerated`）、CLAP は `IS_ENUM`
  （→ `Enumerated`）を写像。CLAP `IS_STEPPED` 単独は count を
  ABI が報告しないため `None` のまま（粗い種別は従来どおり
  `ParamFlags::STEPPED`）。snapshot wire は v18 で trailing
  quantization field を追加し、`capability_relevant_fingerprint`
  の domain を v2 に更新して則を fingerprint に含めた。
- ~~SCN-B/C/D の計測~~ — §3b で計測済み。SCN-B は小 block で
  per-block 固定費が相対的に重いこと、SCN-C はほぼ線列
  スケーリング（buffer wire ×4=64 KB/block）を確認。SCN-D は
  `SegmentLawDelivery` の `law_value` 宣言精度評価で
  ≈1.4 ns/sample-stream・ideal 比 <1e-12・seek 再充填一致を確認。
- ~~consumer 側生成則の実装評価~~ — §3b の `segment_law` consume
  が segment 則直接評価の per-sample コスト（≈1.4 ns/sample-
  stream、oracle 比約 4 倍安）を実測。buffer produce の oracle
  評価が上限寄りであることの定量裏付けになった。

## Verification Notes

- [x] `mise run check`/`test`/`lint`/`fmt-check` Pass（対象 package:
  `ruviform-plugin-core`、`ruviform-audio-plugin-bridge`）
- [x] PoC/Benchmark 実行済み — `cargo bench -p
  ruviform-audio-plugin-bridge --bench control_delivery_poc`、
  結果を `evidence/rf318/` に保存
- [x] 既存 control 契約（#186/#190/#196/#307/#1200）の型・doc・
  wire 形状を変更していない（additive のみ）
- [x] 未計測項目を実測と偽っていない — backend capability の数値は
  全て `None`/0 のまま（未認定 backend を `Verified` に見せない）。
  SCN-B/C/D は 2026-12-12 run で実測済み（§3b と
  `evidence/rf318/control_delivery_poc-bench-2026-12-12.txt` 参照）
- [x] `docs/designs/README.md` index に本書の行を追加
- [x] 2026-12-12 slice: SCN-B/C/D scenario・`SegmentLawDelivery`
  （SCN-D 宣言精度評価）・`F32BufferDelivery`（f32 wire）を
  `control_delivery_poc` に additive 追加し bench を scenario
  パラメータ化。`cargo bench` を `evidence/rf318/
  control_delivery_poc-bench-2026-12-12.txt` に保存。unit test
  13 件 + `rt_` no-alloc lane Pass。`delivered_class()` 帰属規則・
  capability gate・既存 wire 型は不変（計測 scaffolding のみ）。
- [x] 2026-12-12 slice: bridge/node install + `run_call` wiring を
  additive 実装（`NodeControl::InstallChunkPlan`・`ChunkPlanVault`・
  node scratch・Playing gate・`chunk_*` counter/report surface・
  merge source 7 本化）。`tests/control_chunk_delivery.rs` 新規
  7 test が実 `PluginNode` 経由で grid 配送・priming・gate・
  stale 計数・typed reject・vault overflow・置換を固定。
- [x] 2026-12-12 slice: quantization 報告の adapter surfacing。
  `ParamInfoOwned` に `quantization` field を追加（`None` = 未報告
  の誠実な答え。静的 `ParamInfo` は pub field 追加が downstream の
  struct literal を破壊するため据え置き — post-attach snapshot が
  write 判断の正本であり報告経路はそちらに集約）、VST3/CLAP
  adapter の `map_param_quantization` で ABI 報告値を写像、
  parameter snapshot wire を v18 に更新（trailing quantization
  field、decode は未知 tag を `WireError::Malformed` で reject）、
  capability fingerprint domain を v2 に更新。adapter 単体 test
  （VST3 stepCount/kIsList 写像・CLAP flag 写像）と wire codec
  roundtrip test、real-ABI E2E（`test_gain` の `kIsList`/`IS_ENUM`
  → `Enumerated`、`test_fault` の VST3 `stepCount=8` →
  `Stepped{steps:9}`・CLAP `IS_STEPPED` → `None`）を追加。
- [x] 2026-12-13 slice: per-sample grid の capability 認定を
  additive 実装 — bridge `control_delivery` に
  `certify_chunk_delivery`/`ChunkDeliveryCertification` を追加し、
  宣言 grid の mechanism class（`delivered_class`）を capability
  行の honesty level に結び付けて `claimable_class`
  （`min(mechanism, supported_class())`）を返す。request 側交渉
  （`evaluate_control_delivery`）・write gate
  （`check_param_write_delivery`）と対になる delivery 側の格付け。
  `install_chunk_plan` は unstamped のまま（node は backend を
  知らない）。unit test で全 backend × stride と fully-capable
  row を固定。wire 型・capability 行・install semantics は不変。
