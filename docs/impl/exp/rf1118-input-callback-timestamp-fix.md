---
id: "IMPLEXP-Rf1118InputCallbackTimestampFix01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 input callback timestamp contract fix 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-input-callback-timestamp-fix.md"
  references:
    - "docs/impl/ir/rf1118-input-callback-timestamp-fix.md"
    - "evidence/rf1118/input-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 input callback timestamp contract fix 実験記録

## 実験の範囲

本書は Issue `scarecrow173/ruviform#1118` の production input timestamp 契約修正 slice におけるローカル実験結果を記録する。目的は、adapter が原因となって生成していた consumer-visible backward jump を、timestamp clamping ではなく backend invocation instant の正しい保存で除去できることを確認することである。CPAL no-position integration、live input backend、provisioned EXT-L3 の統合受入ではない。

## 契約移行前の red evidence

production 修正前に、新契約を pin する deterministic test へ先行して変更し、次を実行した。

```text
mise run test ruviform-audio-device input_callback_state_split_chunks_share_backend_invocation_instant --lib
```

結果は exit 101 で、対象 test は次の assertion failure を返した。

```text
left:  [764730593000, 764740593000, 764750593000, 764740812800]
right: [764730593000, 764730593000, 764730593000, 764740812800]
```

左側は現行実装が生成した consumer-visible callback series、右側は新契約の期待 series である。この失敗は、旧契約側の per-chunk `callback` 加算と、新契約側の backend invocation instant 共有のどちらか一方しか成立しないことを示す red evidence である。最終的には実装を新契約へ固定し、同じ test が pass することを確認した。

## deterministic regression experiment

`stream::tests::input_callback_state_split_chunks_share_backend_invocation_instant` は、monotonic な backend raw input に対して次を観測した。

| backend input | consumer frames | consumer callback ns | consumer capture ns | frame position |
| --- | ---: | ---: | ---: | ---: |
| 1056 frames, callback 764,730,593,000 / capture 764,708,593,000 / position 1000 | 480 | 764,730,593,000 | 764,708,593,000 | 1000 |
| 同上 | 480 | 764,730,593,000 | 764,718,593,000 | 1480 |
| 同上 | 96 | 764,730,593,000 | 764,728,593,000 | 1960 |
| 480 frames, callback 764,740,812,800 / capture 764,730,593,000 / position 2056 | 480 | 764,740,812,800 | 764,730,593,000 | 2056 |

consumer-visible callback delta series は `0, 0, +10,219,800 ns` であり、負の delta はない。最初の backend input 内で callback が同値なのは、3 件とも同じ backend invocation に属するためである。capture delta series は `+10,000,000, +10,000,000, +2,000,000 ns` であり、frame position は `+480, +480, +96 frames` で進む。capture provenance は 4 件とも `Carried` のままだった。clamp、smoothing、monotonicize は使用していない。

## 境界実験

`convert::tests::chunk_input_timestamp_info_preserves_unreported_capture_and_position` は、`capture: None` と `frame_position: None` を持つ input info を frame offset 4 / 48 kHz で split 合成しても、両方が `None` のままであることを確認した。CPAL path の非報告境界を合成値で埋めない oracle である。

`convert::tests::chunk_input_timestamp_info_overflow_keeps_original` は、capture instant が `i64::MAX - 10` に近い場合に `checked_add` が失敗しても元 capture instant を保持することを確認した。同じ test で frame position が `u64::MAX` に saturate し、wrap しないことを確認した。`callback` は加算対象ではないため、この境界で変化しない。

## canonical verification

OS は Windows x64 である。

| command | exit | observation |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass。vendored CPAL 由来の既存 unused/dead-code warning あり |
| `mise run lint ruviform-audio-device` | 0 | Pass。同 warning は残るが `-D warnings` gate は pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 91、mock integration 16、doctest 6。対象 regression test pass |

`real_input_e2e` と `virtual_endpoint` の test binary は 0 件で、live input endpoint を実行していない。これらはローカル canonical/unit verification の失敗ではなく、後続の integration/EXT-L3 検証境界として NotRun と記録する。

## 事実・推論・未解決

### 事実

- 新実装では同一 backend input packet 由来の分割 chunk が同じ `callback` を保持する。
- `capture` は chunk 先頭 frame offset 分だけ進み、capture provenance は入力値を維持する。
- `frame_position` は chunk 先頭 frame offset 分だけ進む。
- deterministic test で backend raw monotonic input から consumer-visible callback backward jump は発生しなかった。
- `capture: None` / `frame_position: None` の境界は split 後も変わらなかった。
- 上記 canonical verification は exit 0 だった。

### 推論

- attribution slice で確立した adapter 原因層の backward jump 機構は、`callback` への chunk-start offset 加算を除去することで構造的に消える。
- capture progression は media timing 側の責務であり、invocation instant 共有と両立する。

### 未解決

- CPAL no-position path で consumer が capture fallback をどう扱うか。
- live input backend で raw capture jitter が split 最終 chunk margin を超えるか。
- capture provenance を現行 label のまま維持することが長期的な公開契約として十分か。
- upstream SysVAD と R05-R07 の比較結果。

本実験は Issue close の根拠としては使わない。
