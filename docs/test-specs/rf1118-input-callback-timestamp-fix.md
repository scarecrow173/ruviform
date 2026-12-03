---
id: "TSPEC-Rf1118InputCallbackTimestampFix01"
type: "test-spec"
status: "proposed"
title: "rf#1118 input callback timestamp contract fix テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-input-callback-timestamp-fix.md"
  references:
    - "docs/test-specs/rf1118-input-chunk-attribution.md"
    - "docs/test-specs/rf1118-output-callback-timestamp-fix.md"
    - "https://github.com/scarecrow173/ruviform/issues/1118"
metadata:
  issue: 1118
---

# rf#1118 input callback timestamp contract fix テスト仕様

## 目的

production input path が backend invocation instant を保存し、adapter chunk 分割によって consumer-visible `callback` timestamp を逆行させないことを検証する。検証は clamp、smoothing、monotonicize、oracle 緩和ではなく、分割 chunkが同一 invocation instant を共有する構造で示す。あわせて、capture-side media timing が chunk position に従って進み、provenance と `None` 境界が維持されることを検証する。

## deterministic regression test

対象テストは `crates/ruviform-audio-device/src/stream.rs::tests::input_callback_state_split_chunks_share_backend_invocation_instant` とする。

固定条件は次のとおりである。

- channels: 2
- scratch/frame capacity: 480 frames
- sample rate: 48,000 Hz
- capture provenance: `Carried`
- clock domain: `MONOTONIC`
- backend input は 2 回で、raw `callback`/`capture`/`frame_position` は単調増加する
- 1 回目: 1056 frames、callback = 764,730,593,000 ns、capture = 764,708,593,000 ns、frame position = 1000
- 2 回目: 480 frames、callback = 764,740,812,800 ns、capture = 764,730,593,000 ns、frame position = 2056

期待する consumer 観測は次のとおりである。

| consumer callback index | frames | callback timestamp ns | capture timestamp ns | frame position |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 480 | 764,730,593,000 | 764,708,593,000 | 1000 |
| 1 | 480 | 764,730,593,000 | 764,718,593,000 | 1480 |
| 2 | 96 | 764,730,593,000 | 764,728,593,000 | 1960 |
| 3 | 480 | 764,740,812,800 | 764,730,593,000 | 2056 |

`callback` series は非減少であり、最後の delta は `+10,219,800 ns` である。最初の backend input 内の 3 chunk では `callback` が同値で、`capture` だけが +0 ms / +10 ms / +20 ms 進む。`frame_position` は 480 frames ごとに進み、capture provenance は 4 件とも `Carried` のままである。

## per-chunk synthesis 単体テスト

`crates/ruviform-audio-device/src/convert.rs` の input timestamp 単体テストは次を固定する。

- chunk 分割時、全 chunk の `callback` が base invocation instant と一致する
- chunk 分割時、`capture` が `frame_offset * 1e9 / sample_rate` ns だけ進む
- chunk 分割時、`frame_position` が frame offset だけ進む
- capture provenance と clock domain が変わらない
- `capture: None` は `None` のまま維持される
- `frame_position: None` は `None` のまま維持される
- capture `checked_add` 失敗時は元 capture instant を保持する
- `frame_position` 加算は `u64::MAX` で saturate し、wrap しない
- 単一 chunk では timestamp/info が変化しない

## canonical verification

本 slice のローカル canonical verification は次とする。

- `mise run fmt-check`
- `mise run check ruviform-audio-device`
- `mise run lint ruviform-audio-device`
- `mise run test ruviform-audio-device`

これらは変更範囲に比例したローカル検証であり、merge 後統合検証の成功ではない。CPAL no-position integration impact、live input backend evidence、Windows EXT-L3 evidence、upstream SysVAD 比較は本 slice では NotRun とし、後続で確認する。

## Pass 規則

1. deterministic regression test が上表の frames/callback/capture/frame_position series に一致する。
2. callback series が非減少で、backward delta を持たない。
3. capture series と frame position series が chunk position に従って進む。
4. capture provenance が維持される。
5. per-chunk synthesis 単体テストと境界テストがすべて pass する。
6. output path production semantics が変更されていない。
7. 上記 canonical verification が exit 0 で終了する。

## Fail 規則

次のいずれかの場合 Fail とする。

- 分割 chunk の `callback` が backend invocation instant と異なる。
- 近接した次 backend input に対して consumer-visible `callback` が逆行する。
- `capture`/`frame_position` が chunk position に従って進まない。
- `capture`/`frame_position` の `None` 境界が変わる。
- 修正が clamp/smoothing/monotonicize/fresh-QPC 置換で実現されている。
- output path production semantics が変更されている。
- canonical verification が失敗する。

## NotRun / Deferred

- CPAL no-position integration impact: NotRun。本 slice は unit/deterministic oracle に限定する。
- live input backend / provisioned audio path / Windows EXT-L3 evidence: NotRun。後続の検証境界で実施する。
- upstream SysVAD comparison / R05-R07: NotRun。後続 slice。
- capture provenance model の再分類: Deferred。公開契約と consumer compatibility の判断が必要である。
