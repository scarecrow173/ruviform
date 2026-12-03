---
id: "TSPEC-Rf1118InputChunkAttr01"
type: "test-spec"
status: "proposed"
title: "rf#1118 input split chunk timestamp attribution test"
created: "2026-12-03"
updated: "2026-12-03"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  changes:
    added:
      - type: "file"
        path: "docs/test-specs/rf1118-input-chunk-attribution.md"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on: []
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "../specs/rf1118-input-chunk-attribution.md"
    - "../designs/rf1118-input-chunk-attribution.md"
  refines: []
  refined-by: []
  derives-from: []
  derived-by: []
  verifies:
    - "../specs/rf1118-input-chunk-attribution.md"
  verified-by: []
  references:
    - "../../evidence/rf1118/input-chunk-attribution.md"
  defers: []
  deferred-by: []
---

# rf#1118 input split chunk timestamp attribution test

## Purpose

input adapter が大きな backend input buffer を consumer chunk に分割するとき、現行契約の timestamp synthesis が consumer-visible timestamp を逆行させ得るかを deterministic に分類する。production 修正の oracle ではない。現行の不利な挙動を再現し、first broken layer を ruviform adapter に限定するための attribution test である。

## Feature

`InputCallbackState` / `read_interleaved` の per-chunk `InputCallbackInfo` 合成（`ruviform-audio-device`）。

## Rules

- Rule: backend raw input の `callback` と `capture` は単調増加でなければならない。
- Rule: 1056 frames / capacity 480 frames / 48 kHz の backend input は consumer frames `[480, 480, 96]` に分割されなければならない。
- Rule: 現行契約では nonzero frame offset chunk の `callback` と `capture` に同じ frame-time offset が加算される。
- Rule: `frame_position` は chunk 先頭 frame 数だけ進み、逆行しない。
- Rule: provenance と clock domain は現行契約どおり変わらない。
- Rule: fixture は adapter 後の逆行を pin するが、それを production の望ましい契約として承認しない。

## Deterministic Example

- Given stereo / capacity 480 frames / sample rate 48 kHz / provenance `Carried` / clock domain `MONOTONIC`
- Given first backend input: 1056 frames, raw callback `764.730593000 s`, raw capture `764.708593000 s`, frame position `Some(1000)`
- Given next backend input: 480 frames, raw callback `764.740812800 s`, raw capture `764.730593000 s`, frame position `Some(2056)`
- Given raw callback delta `+10.2198 ms` and raw capture delta `+22 ms`
- When adapter splits the first backend input into `[480, 480, 96]` and then delivers the second input as `[480]`
- Then consumer frames are `[480, 480, 96, 480]`
- Then consumer callback times are base `+0 ms / +10 ms / +20 ms / +10.2198 ms`
- Then the callback delta from the third item to the fourth item is `−9.7802 ms`
- Then consumer capture times are base `+0 ms / +10 ms / +20 ms / +22 ms` and remain monotonic
- Then consumer frame positions are `1000 / 1480 / 1960 / 2056` and remain monotonic

## Classification Oracle

| 系列 | raw backend | consumer-visible | 判定 |
| --- | --- | --- | --- |
| `callback` | 単調 | −9.7802 ms の逆行 | measured regression |
| `capture` | 単調 | 単調 | no regression in this fixture |
| `frame_position` | 単調 | 単調 | no regression in this fixture |

first broken layer は adapter timestamp synthesis である。fixture は CPAL/driver/WASAPI/QPC/device position の raw failure を含まない。CPAL no-position path を再現するためではなく、CPAL/WASAPI 共通の `InputCallbackState` seam で timestamp synthesis だけを決定的に測るため、`frame_position` は `Some` を使う。

## Pass Criteria

- [x] `stream::tests::input_callback_state_close_backend_callbacks_can_reverse_consumer_callback` が pass する
- [x] raw backend `callback`/`capture` の単調性が test 内で assertion される
- [x] consumer `callback` の −9,780,200 ns delta が pin される
- [x] consumer `capture`/`frame_position` の単調性が同じ fixture で区別される
- [x] `mise run test ruviform-audio-device` が exit code 0 で pass する

## Guarantees

- fixture は allocation を測るものではなく、既存の RT allocation test を変更しない
- backend raw timestamp が既に逆行する入力を adapter が補正するかは対象外であり、pass-through 契約を変えない
- 合成 artifact を clamp/smoothing で隠すことは検証しない
- live input backend、provisioned audio path、EXT-L3 evidence は NotRun であり、この test の結果で代替しない

## Non-goals

- production input semantics を修正した後の oracle
- capture provenance をどう変更すべきかの互換性検証
- CPAL no-position path を通した integration test
- upstream SysVAD や driver timestamp accuracy の測定
