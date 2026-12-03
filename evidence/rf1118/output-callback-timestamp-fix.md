---
id: "EVID-Rf1118OutputCallbackTimestampFix01"
type: "evidence"
status: "proposed"
title: "rf#1118 output callback timestamp contract fix evidence"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  references:
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
    - "docs/test-specs/rf1118-output-callback-timestamp-fix.md"
    - "docs/impl/ir/rf1118-output-callback-timestamp-fix.md"
    - "docs/impl/exp/rf1118-output-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 output callback timestamp contract fix evidence

## evidence の意味境界

本書は production output timestamp 契約修正 slice のローカル evidence index である。merge 後 provisioned run、Windows EXT-L3、upstream SysVAD 比較、Issue close の証拠ではない。核心は、backend raw monotonic input に対して adapter chunk 分割後の consumer-visible `callback` series が逆行せず、かつその結果が clamp/smoothing ではなく invocation instant 共有によって得られることである。

## deterministic regression evidence

対象: `crates/ruviform-audio-device/src/stream.rs::tests::output_callback_state_split_chunks_share_backend_invocation_instant`

固定条件: channels 2、capacity 480 frames、48 kHz。backend raw callback instant は単調増加する。

| backend input | consumer frames | consumer callback ns | consumer playback ns |
| --- | ---: | ---: | ---: |
| 1056 frames, callback 764,718,593,000 / playback 764,730,593,000 | 480 | 764,718,593,000 | 764,730,593,000 |
| 同上 | 480 | 764,718,593,000 | 764,740,593,000 |
| 同上 | 96 | 764,718,593,000 | 764,750,593,000 |
| 480 frames, callback 764,728,812,800 / playback 764,750,812,800 | 480 | 764,728,812,800 | 764,750,812,800 |

観測 series:

- frames: `[480, 480, 96, 480]`
- callback: `[764718593000, 764718593000, 764718593000, 764728812800]` ns
- playback: `[764730593000, 764740593000, 764750593000, 764750812800]` ns
- callback delta: `0, 0, +10,219,800` ns — backward jump なし
- playback は最初の backend callback 内で +0/+10/+20 ms 進む

旧 attribution test の series `[764718593000, 764728593000, 764738593000, 764728812800]` ns と `-9,780,200` ns delta は、修正後 production semantics では発生しない。新しい series は clamp で作られたものではなく、chunk 0/1/2 が同じ backend invocation instant を共有する構造の結果である。

## canonical verification

| command | exit | result |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 89、integration 16、doctest 6。対象 regression test pass |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass |
| `mise run test ruviform-audio-test` | 0 | Pass。cpal probe unit 4 pass / EXT-L3 1 ignored、native probe unit 3 pass / EXT-L3 1 ignored、os_endpoint unit 40 pass / 3 ignored |

vendored CPAL の既存 dead-code warning は残るが、本 slice の変更ではなく、修正も抑制もしていない。

## input path investigation

状態: measured attribution **NotRun**、production input 修正 **Deferred**。

構造上の事実:

- `crates/ruviform-audio-device/src/convert.rs::read_interleaved` は input packet を scratch capacity ごとの chunk に分割する。
- `chunk_input_timestamp_info` は `callback` と `capture` の双方へ `frame_offset * 1e9 / sample_rate` ns を加算し、`frame_position` を進める。
- `InputTimestamp.callback` は host-observed delivery instant と定義されるため、`callback` 加算には output と同型の契約緊張がある。
- 一方、`capture` は frame 0 の capture instant であり、chunk 先頭へ進めることは media timing として意味を持つ。output と機械的に同じ修正を適用できない。
- WASAPI-native path では backend-measured な chunk 0 capture と synthesized な chunk 1 以降 capture が同じ provenance label を共有しうるという、input 固有の論点がある。
- round-trip input timestamp regression gate は存在するが、rf#1118 の measured evidence は output path に限定される。input の user-visible regression は未測定である。

したがって本 slice は input production semantics を変更しない。input 側の実害測定、`callback` semantics、`capture` provenance の扱いは後続の設計/計測に残す。

## oracle / evidence impact

- rf1034 oracle は strict `<` の regression を数え、同値繰り返しを regression としない。分割 chunk の同値 `callback` は oracle 緩和なしに適合する。
- `os_endpoint.rs` と `cpal_wasapi_clock_probe.rs` の Pass/Fail oracle は変更していない。
- adapter interval、playback lead、probe model residual などの raw diagnostic series は semantics 変化により解釈が変わりうるが、修正後も truthful observation であり、gate ではない。
- `callback` を media position として使う解釈は修正後契約では誤用である。media timing には `playback` を使う。

## 未検証 / 後続

- provisioned rf1034 baseline case の複数回連続 run における effective regressions 0: **NotRun**。merge 後に Coordinator が確認する。
- Windows EXT-L3 evidence: **NotRun**。本 slice では manual EXT-L3 lane を実行していない。
- upstream SysVAD comparison / R05-R07: **NotRun**。後続 slice。
- docs index: 編集していない。Coordinator が統合時に整備する。
