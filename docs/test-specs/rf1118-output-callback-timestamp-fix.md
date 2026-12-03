---
id: "TSPEC-Rf1118OutputCallbackTimestampFix01"
type: "test-spec"
status: "proposed"
title: "rf#1118 output callback timestamp contract fix テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
  references:
    - "docs/test-specs/rf1118-adapter-chunk-attribution.md"
    - "docs/test-specs/chunk-timestamp-contracts.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 output callback timestamp contract fix テスト仕様

## 目的

production output path が backend invocation instant を保存し、adapter chunk 分割によって consumer-visible `callback` timestamp を逆行させないことを検証する。検証は clamp、smoothing、monotonicize、oracle 緩和ではなく、分割 chunk が同一 invocation instant を共有する構造で示す。

## deterministic regression test

対象テストは `crates/ruviform-audio-device/src/stream.rs::tests::output_callback_state_split_chunks_share_backend_invocation_instant` とする。

固定条件は次のとおりである。

- channels: 2
- scratch/frame capacity: 480 frames
- sample rate: 48,000 Hz
- backend callback 入力は 2 回で、raw callback instant は単調増加する
- 1 回目: 1056 frames、callback = 764,718,593,000 ns、playback = 764,730,593,000 ns
- 2 回目: 480 frames、callback = 764,728,812,800 ns、playback = 764,750,812,800 ns

期待する consumer 観測は次のとおりである。

| consumer callback index | frames | callback timestamp ns | playback timestamp ns |
| ---: | ---: | ---: | ---: |
| 0 | 480 | 764,718,593,000 | 764,730,593,000 |
| 1 | 480 | 764,718,593,000 | 764,740,593,000 |
| 2 | 96 | 764,718,593,000 | 764,750,593,000 |
| 3 | 480 | 764,728,812,800 | 764,750,812,800 |

`callback` series は非減少であり、最後の delta は `+10,219,800 ns` である。最初の backend callback 内の 3 chunk では `callback` が同値で、`playback` だけが +0 ms / +10 ms / +20 ms 進む。この同値繰り返しは rf1034 の単調非減少契約で regression ではない。

## per-chunk synthesis 単体テスト

`crates/ruviform-audio-device/src/convert.rs` の output timestamp 単体テストは次を固定する。

- chunk 分割時、全 chunk の `callback` が base invocation instant と一致する
- chunk 分割時、`playback` が `frame_offset * 1e9 / sample_rate` ns だけ進む
- `playback: None` は `None` のまま維持される
- playback `checked_add` 失敗時は元 playback instant を保持し、callback は変わらない
- 単一 chunk では callback/playback とも変化しない

input path の既存単体テストは、本 slice で input semantics を変更しないことを示すため、そのまま Pass する必要がある。input の同型修正を要求するテストへ置き換えない。

## canonical verification

本 slice のローカル canonical verification は次とする。

- `mise run fmt-check`
- `mise run check ruviform-audio-device`
- `mise run lint ruviform-audio-device`
- `mise run test ruviform-audio-device`
- `mise run check ruviform-audio-test`
- `mise run lint ruviform-audio-test`
- `mise run test ruviform-audio-test`

これらは変更範囲に比例したローカル検証であり、merge 後統合検証の成功ではない。rf1034 baseline case の複数回 provisioned run、Windows EXT-L3 evidence、 upstream SysVAD 比較は本 slice では NotRun とし、merge 後または後続 slice で Coordinator が確認する。

## Pass 規則

1. deterministic regression test が上表の frames/callback/playback series に一致する。
2. callback series が非減少で、backward delta を持たない。
3. playback series が chunk 内で +0/+10/+20 ms 進む。
4. output per-chunk synthesis 単体テストがすべて pass する。
5. input path production semantics を変更していないことを diff と既存 input tests で確認できる。
6. 上記 canonical verification が exit 0 で終了する。

## Fail 規則

次のいずれかの場合 Fail とする。

- 分割 chunk の `callback` が backend invocation instant と異なる。
- 近接した次 backend callback に対して consumer-visible `callback` が逆行する。
- `playback` offset が欠ける、または chunk 順序と一致しない。
- 修正が clamp/smoothing/monotonicize/fresh-QPC 置換で実現されている。
- input path production semantics が変更されている。
- canonical verification が失敗する。

## NotRun / Deferred

- input path measured attribution: NotRun。構造上の同型性は調査済みだが、measured evidence はない。
- input path production semantics 修正: Deferred。input では `capture` が media timing を直接表し、`capture` provenance の扱いなど output にない設計論点がある。
- rf1034 provisioned multi-run effective regressions 0: NotRun。merge 後の統合検証で確認する。
- upstream SysVAD comparison / R05-R07: NotRun。後続 slice。
