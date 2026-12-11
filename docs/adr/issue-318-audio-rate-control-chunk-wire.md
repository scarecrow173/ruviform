---
id: "ADR-20261211-rf318-control-chunk-wire"
type: "adr"
status: "accepted"
title: "Issue #318 audio-rate control delivery — Event Chunks wire representation selection"
created: "2026-12-11"
updated: "2026-12-11"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/318"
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
    - "parameter-control-events-contract-placement-and-deferral-of-generic-control-grap.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/designs/issue-318-audio-rate-control-delivery-design.md"
    - "docs/designs/issue-318-audio-rate-control-delivery-poc.md"
    - "docs/designs/rf1200-scheduled-control-contract.md"
    - "docs/designs/issue-186-param-control-events-detailed.md"
  refines:
    - "parameter-control-events-contract-placement-and-deferral-of-generic-control-grap.md"
  refined-by: []
  derives-from: []
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "https://github.com/scarecrow173/synvelis/issues/138"
    - "https://github.com/scarecrow173/ruviform/issues/316"
  defers: []
  deferred-by: []
metadata:
  adr:
    decision-makers: ["scarecrow173"]
    consulted: []
    informed: []
---

# Issue #318 audio-rate control delivery — Event Chunks wire representation selection

## Context and Problem Statement

Issue #318 の契約設計（`issue-318-audio-rate-control-delivery-design.md`、
D1–D8）と PoC/Benchmark（`issue-318-audio-rate-control-delivery-poc.md`、
PR #1275）は、audio-rate control stream の **wire 表現を未決** のまま残した。
Issue 本文は「Param Ramp / Event Chunks / Per-sample Buffer を
PoC/Benchmark で比較し、型・ABI・Rate Conversion/Smoothing/Quantization
を確定する」ことを要求する。本 ADR はその確定を行う。

計測結果（SCN-A: 48 kHz / 512 frame block / 4 stream / 8192 frame
period、i9-9900K、criterion 0.8.2、produce+consume 合計/block）:

| 方式 | CPU/block | transient wire/block | offline 精度 |
| --- | --- | --- | --- |
| Param Ramp | ≈1.74 µs | 64 B（descriptor 32 B×2） | 理想関数と max abs error < 1e-12 |
| Event Chunks stride32 | ≈2.97 µs | 3 072 B（Event 48 B×64） | staircase、解析上界 `slope×stride` ≈4.7e-3 |
| Event Chunks stride512 | ≈0.96 µs | 192 B（Event 48 B×4） | 同上界 ≈7.5e-2（block-rate 相当） |
| Per-sample Buffer | ≈7.36 µs | 16 384 B（f64×2048） | oracle 値を verbatim、誤差 0 |

全方式とも block 周期 10.67 ms の 0.07% 以下であり、**CPU は方式選択の
決定打にならない**。wire bytes・精度・ABI 複雑度が優位を決める。

決定すべき論点:

1. `ControlStreamSegment`（表現非依存の契約単位）を plugin/adapter へ
   運ぶ wire 表現をどれにするか。
2. wire 表現に伴う型・ABI・Rate Conversion・Smoothing・Quantization
   の確定形。
3. 実 CLAP/VST3 plugin ABI へ降ろせるか（Issue 受入は正規 ABI Test
   Plugin での検証を要求する）。

## Decision Drivers

* 実 plugin ABI の制約: CLAP `clap_event_param_value` と VST3
  `IParamValueQueue` はどちらも **point event 機構** であり、
  per-sample 連続関数・segment descriptor・dense buffer を native に
  載せる primitive を持たない。closed plugin へは最終的に point
  event 列へ lowering される。
* 既存経路の再利用: `Event`/`EventKind::ParamValue`/`EventList` と
  `TransportPlan`→`span_event_window`→`build_call_event_list`→
  `PluginEndpoint::process`→adapter の全経路が既に実動作しており、
  Event Chunks はこの wire 型をそのまま使える（新規 wire 型ゼロ）。
* 精度の誠実さ（design D8）: 到達精度は `ControlDeliveryClass` で
  名指しし、未計測・未実装を Pass と表示しない。chunk の staircase
  誤差は `max_slope × stride` で解析的に有界であり、stride を
  precision/cost の連続 knob として consumer が選べる。
* RT 契約: noalloc/no blocking・bounded scratch・activation 時前倒し
  確保（D6）。materialize は caller scratch への bounded write のみ。
* additivity: 既存 `Event`/`EventKind`/`EventList`/`ParamValue`/
  `ParamWriteMeans`/`check_param_write`/`AdapterCapability` の意味・
  wire 形状を変更しない。

## Considered Options

* **Param Ramp**: segment descriptor（target・絶対位置・端点値・補間則、
  PoC では 32 B）を block あたり高々 segment 境界数だけ送り、plugin 側が
  segment state を保持して per-sample 評価する。wire 最小・`Linear` 則を
  f64 精度で厳密評価できる（<1e-12）。
* **Event Chunks**: 理想関数を絶対 control-tick grid 上で sampling し、
  実 `Event`/`EventKind::ParamValue`/`EventList` で配送。plugin 側は
  既存 semantics どおり zero-order hold。stride で精度/cost を連続調整
  （stride512 は現行 block-rate 経路の等価 baseline）。
* **Per-sample Buffer**: consumer が全 sample を評価し dense f64 buffer
  を送る。plugin 側は copy のみで最速 consume だが、wire は 16 KB/block
  と最大、かつ plugin 標準側に対応 primitive が存在しない。

## Decision Outcome

**V1 の canonical wire は Event Chunks とする。** `ControlStreamSegment`
は絶対 frame-tick grid（`ControlChunkGrid`、`TransportFrame` domain、
stride frames・絶対 tick 0 アンカー）上の chunk 点へ materialize され、
`EventKind::ParamValue` event として既存 `EventList` 経路をそのまま
通る。Param Ramp / Per-sample Buffer は **V1 の canonical wire から
除外** するが、契約上の禁止ではない — cooperative backend
（segment 評価を plugin/adapter が実行できる相手）向けの additive な
代替表現として将来開きうる。

### 型・ABI の確定

* **wire 型は新規ゼロ**: chunk は既存 `Event{frame_offset,
  kind: EventKind::ParamValue(ParamEvent{param_id, value: ParamValue})}`
  そのものである。`EventList` の ordering・offset bound・zero-frame
  flush・same-offset last-wins semantics を全て継承する。新規 wire 型・
  `Event::reserved` の暗黙利用・`EventKind` variant 追加はいずれも
  行わない。
* **契約側の追加型**（`ruviform-plugin-core::control_delivery`、
  additive）: `ControlChunkGrid`（宣言 grid）、`ResolvedControlSegment`
  （frame-tick 解決済み区間）、`resolve_control_segments` /
  `materialize_control_chunks`（segment 列 → call window の chunk
  `EventList` への純粋 materialize）、`ControlShape::law_value` /
  `ParamQuantization::apply`（則評価と報告量子化の適用）。
* **class の意味を精密化**: `ControlDeliveryClass::AudioRateStream` は
  「block 未満の grid 粒度で segment 由来の control stream を配送する」
  class であり、**per-sample 連続評価を意味しない**。chunk 配送の値意味は
  「宣言則を grid 点で評価し zero-order hold で保持」であり、理想則との
  乖離は `max_slope × stride` で有界・決定的である。この乖離は capability
  /consent の `ErrorBudget` が扱う値誤差であり、輸送遅延でも暗黙降格でも
  ない。per-sample 厳密評価が必要な consumer は stride を下げる
  （stride 1 が密 limit）か、将来の cooperative 表現を要求する。
* **wire 上の識別子を持たないことの意味**: chunk event は wire 形状上
  `TimedEvent` の `ParamValue` と区別できない。これは意図であり、
  `AudioRateStream` class は wire tag ではなく **契約・capability の
  区別**である — `ParamWriteMeans::AudioRateStream` の write 宣言は
  `check_param_write_delivery` の capability floor を通り、segment
  materialize 経路の存在・budget は `ControlDeliveryCapability` 行が
  認定する。plugin が event の出自を知る必要はない（到達する値列と
  適用 semantics は同一）。

### Rate Conversion の確定

* chunk 位置は **絶対 frame tick**（plan `frame_base` tick =
  `position_ticks` 座標）上の `tick.rem_euclid(stride) == 0` の grid。
  block 相対・call 相対の grid は採用しない — 絶対 grid は seek/loop/
  tempo plan 変更を跨いで位置が安定し、`MediaTime`→`position_ticks`→
  engine frame の既存有理数経路だけで解決できる。
* segment 端点の `MediaTime` → tick 変換は `media_time_ticks`
  （`convert_exact`、非表現は defined skip + counter）を唯一の権威と
  する。f64 seconds 中間表現は使わない（rf#1225 と同規則）。
* V1 の domain は `ControlRateDomain::TransportFrame` のみ。
  `AudioSample` / `DeclaredControlTick` domain の segment は
  materialize せず defined skip + counter とし、capability
  `supported_domains` が対応を名乗れるまで request しない。
* 則評価の `progress`（segment 内位置比）は `f64` — 値域であり時刻
  権威ではない。位置は全て整数 tick のまま。

### Smoothing の確定

* 則の権威は `ControlShape.interpolation` のまま（D4 不変）。
  materialize は `Step`（zero-order hold、grid 標本がそのまま配送値）
  と `Linear`（grid 点での線形評価値を hold 配送 — staircase 誤差
  `≤ max_slope×stride`）を扱う。それ以外の則は defined skip であり、
  別則での近似・silent fallback はしない。
* plugin/adapter 側の追加 smoothing は契約が保証しない（D4 の所有境界
  不変）。

### Quantization の確定

* `ParamQuantization` は報告値のまま。materialize は
  `Continuous`/`None` は恒等、`Stepped{steps}` は `[0,1]` を `steps`
  等分した `steps` 段階への丸め（分母 `steps-1`、端点含む）を適用する。
  `Enumerated` は legal values payload が未定義のため materialize
  不能として defined skip + counter とする（近似・先頭値代用をしない）。
* backend 報告経路（VST3 `stepCount`/CLAP enum/values の adapter
  surfacing）は引き続き Deferred — 本 ADR は wire 選択のみを確定し、
  報告 gap を隠さない。

### Param Ramp / Per-sample Buffer を canonical にしない理由

* **Param Ramp**: plugin 側 segment 評価 state と descriptor wire 型の
  新設が要り、closed CLAP/VST3 plugin では結局 adapter が per-sample
  評価して dense point event へ lowering するしかない — その時点で
  wire 上の得は消え、stride 1 の chunk 列と同じ native 形に退化する。
  cooperative backend 向け additive 代替として残す価値はあるが、
  universal path としては Event Chunks が厳密に優位（wire 型ゼロ・
  全 backend で同一 lowering・stride で精度を連続調整可能）。
* **Per-sample Buffer**: 16 KB/block（stride32 chunk の 5.3 倍、
  ramp の 256 倍）の dense 転送路を要し、plugin 標準に対応 primitive
  がない。CPU 優位（consume 171 ns）は buffer が「評価を consumer に
  全委譲する」ことの裏返しで、plugin が則を適用する契約（D4）と
  整合しない。strictly dominated。

## Consequences

* Good, because: wire 型・ABI の追加がゼロで、既存 `EventList` 経路・
  `build_call_event_list`・全 backend adapter lowering がそのまま使える。
  stride が precision/cost の連続 knob になり、SCN-A 計測の全 cell が
  同一契約でカバーされる。materialize は pure・scratch bounded・
  決定的で、D6/D7/D8 をそのまま満たす。
* Bad, because: `Linear` 則の chunk 配送は staircase 近似であり、
  per-sample 厳密ではない。誤差は stride と content slope の積で
  有界だがゼロではなく、精度要求の高い consumer は stride を下げる
  必要がある（wire/CPU コストは stride にほぼ反比例して増える）。
  seek/loop/activation 直後の held-value 再充填（priming）は本 slice
  の materialize 範囲外で、実装 slice が chase/re-prime を接続する。
* 中立的: `AudioRateStream` class の到達精度は「grid 粒度 +
  bounded hold error」であり、per-sample-exact を名乗らない。
  capability row が `Verified` になれるのは実 ABI lane での実測後
  のみ（D8 不変）。

## Confirmation

* `resolve_control_segments`/`materialize_control_chunks` の unit
  test: grid 整列・絶対 tick アンカー・segment 境界（半開区間）・
  Step/Linear 則・quantization 適用・stale/unsupported/unrepresentable/
  degenerate/unmaterializable/capacity の各 counter・EventList valid・
  同一入力の決定性（D7）。
* `assert_no_alloc` lane: materialize 経路が alloc なしで動くこと
  （D6）。
* 実 ABI Test Plugin での配送精度・frame offset・process boundary・
  clock/transport 変化の検証は後続 slice（本 ADR は wire を確定する
  だけで、capability `Verified` を主張しない）。

## Implementation Plan

* Affected paths（本 slice）: `crates/ruviform-plugin-core/src/
  control_delivery.rs`（`ControlChunkGrid`/`ResolvedControlSegment`/
  `resolve_control_segments`/`materialize_control_chunks`/
  `ControlShape::law_value`/`ParamQuantization::apply` と unit test）、
  `crates/ruviform-plugin-core/src/lib.rs`（re-export）、
  `crates/ruviform-plugin-core/tests/control_delivery.rs`（rt
  no-alloc lane）、本 ADR と `docs/adr/README.md` index、
  `docs/designs/issue-318-audio-rate-control-delivery-poc.md` の
  未決節の wire 選択行。
* Patterns to follow: `media_time_ticks`（位置→tick の唯一権威）、
  `EventList::new` の sorted/offset 契約、`build_call_event_list` の
  caller-scratch/no-alloc 形状、`ChaseStats`/`MergeOutcome` の
  「失われ方を見せる」counter、`#[non_exhaustive]` 公開 enum、
  `**RT contract:**` doc ラベル。
* Patterns to avoid: f64 seconds 中間表現、`Event::reserved` 利用、
  block 相対 grid、silent な則近似・量子化・降格、wire 型の新設、
  capability `Verified` の先行主張。
* Dependencies or configuration: 追加依存なし（`ruviform-media-core`
  の `media_time_ticks`/`TimeBase`/`PlanGeneration` を再利用）。

## Verification

* [ ] `mise run fmt-check`/`check`/`lint`/`test`（`ruviform-plugin-core`）
  exit 0
* [ ] materialize の決定性・grid・境界・則・量子化・counter の unit
  test Pass
* [ ] rt no-alloc lane Pass
* [ ] 既存 control 契約（#186/#190/#196/#307/#1200）の型・wire 形状を
  変更していない（additive のみ）

## Pros and Cons of the Options

### Event Chunks（採用）

* Good: 新規 wire 型ゼロで既存 `EventList`/adapter 経路を全 backend
  で再利用。実 CLAP/VST3 の native param event 機構と同形であり
  lowering が自明。stride が precision/cost の連続 knob。materialize
  は pure・bounded・決定的。
* Bad: `Linear` 則は staircase 近似（`≤ max_slope×stride`）で
  per-sample 厳密ではない。密 stride では event 数・wire が増える
  （stride1 で 512 event/block/stream）。

### Param Ramp

* Good: wire 最小（64 B/block）、`Linear` を f64 で厳密評価、
  consume 1.71 µs。
* Bad: descriptor wire 型 + plugin 側評価 state の新設が要る。
  closed plugin では adapter が per-sample 評価して dense point
  event へ lowering するため native 側の得が消える。cooperative
  backend 限定の価値しかなく、V1 universal path としては過剰。

### Per-sample Buffer

* Good: consume 最速（171 ns）、oracle 値を verbatim 配送で offline
  誤差 0。
* Bad: 16 KB/block の最大 wire、plugin 標準に primitive なし、
  評価を consumer に全委譲するため D4 の「宣言則を plugin/adapter
  が適用」契約と整合しない。strictly dominated。

## More Information

* 一次要件: [Issue #318](https://github.com/scarecrow173/ruviform/issues/318)
  （改訂本文: PoC・予算策定・ADR・実装・検証を本 Issue で独立して
  進める）。上流設計: `docs/designs/issue-318-audio-rate-control-
  delivery-design.md`（D1–D8）、`docs/designs/issue-318-audio-rate-
  control-delivery-poc.md`（Scenario/予算/計測）。
* 計測証拠: `evidence/rf318/control_delivery_poc-bench-2026-12-11.txt`。
* 関連 Issue: [#186](https://github.com/scarecrow173/ruviform/issues/186)
  [#190](https://github.com/scarecrow173/ruviform/issues/190)
  [#196](https://github.com/scarecrow173/ruviform/issues/196)
  [#307](https://github.com/scarecrow173/ruviform/issues/307)
  [#1200](https://github.com/scarecrow173/ruviform/issues/1200)
  [#316](https://github.com/scarecrow173/ruviform/issues/316)
  （Delayed Feedback のみ）。
