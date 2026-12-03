---
id: "IMPLEXP-Rf1118OutputCallbackTimestampFix01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 output callback timestamp contract fix 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-output-callback-timestamp-fix.md"
  references:
    - "docs/impl/ir/rf1118-output-callback-timestamp-fix.md"
    - "evidence/rf1118/output-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 output callback timestamp contract fix 実験記録

## 実験の範囲

本書は Issue `scarecrow173/ruviform#1118` の production output timestamp 契約修正 slice におけるローカル実験結果を記録する。目的は、adapter が原因となって生成していた consumer-visible backward jump を、timestamp clamping ではなく backend invocation instant の正しい保存で除去できたことを確認することである。provisioned EXT-L3 multi-run の統合受入ではない。

## 契約移行中の red evidence

契約 revision の途中では、`convert::tests::write_interleaved_offsets_only_playback_per_chunk` が `left: 84333, right: 1000` で失敗した。この失敗は、旧契約側の per-chunk `callback` 加算と、新契約側の backend invocation instant 共有のどちらか一方しか成立しないことを示す移行時の red evidence である。最終的には実装を新契約へ固定し、テスト oracle を意味論修正として新契約へ更新した。

旧 attribution test が pin していた series `[764718593000, 764728593000, 764738593000, 764728812800]` ns は、修正後の production semantics では発生しない。regression test は後述の非減少 series を pin する形へ置き換えた。

## deterministic regression experiment

`stream::tests::output_callback_state_split_chunks_share_backend_invocation_instant` は、monotonic な backend raw callback input に対して次を観測した。

| backend input | consumer frames | consumer callback ns | consumer playback ns |
| --- | ---: | ---: | ---: |
| 1056 frames, callback 764,718,593,000 / playback 764,730,593,000 | 480 | 764,718,593,000 | 764,730,593,000 |
| 同上 | 480 | 764,718,593,000 | 764,740,593,000 |
| 同上 | 96 | 764,718,593,000 | 764,750,593,000 |
| 480 frames, callback 764,728,812,800 / playback 764,750,812,800 | 480 | 764,728,812,800 | 764,750,812,800 |

consumer-visible callback delta series は `0, 0, +10,219,800 ns` であり、負の delta はない。最初の backend callback 内で callback が同値なのは、3 件とも同じ backend invocation に属するためである。playback delta series は `+10,000,000, +10,000,000, +219,800 ns` であり、chunk 内 media timing だけが進む。clamp、smoothing、monotonicize は使用していない。

## canonical verification

| command | exit | observation |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass。vendored CPAL 由来の既存 dead-code warning あり |
| `mise run lint ruviform-audio-device` | 0 | Pass。同 warning は残るが `-D warnings` gate は pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 89、integration 16、doctest 6。対象 regression test pass |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass |
| `mise run test ruviform-audio-test` | 0 | Pass。cpal probe unit 4 pass / EXT-L3 1 ignored、native probe unit 3 pass / EXT-L3 1 ignored、os_endpoint unit 40 pass / 3 ignored |

`mise run test ruviform-audio-test` では `cpal_wasapi_scheduling_probe`、`native_wasapi_scheduling_probe`、provisioned endpoint 依存の os_endpoint cases が ignored のままである。これらはローカル canonical/unit verification の失敗ではなく、manual EXT-L3 / provisioned lane として NotRun と記録する。

## input path の調査結果

input path にも output と同型の chunk timestamp synthesis がある。`read_interleaved` が backend input packet を scratch capacity で分割し、`chunk_input_timestamp_info` が `callback` と `capture` を同量進め、`frame_position` を frame offset 分進める。

input では `capture` が frame 0 の capture instant なので、capture を進めること自体は media timing として意味を持つ。一方で `callback` は host-observed delivery instant と定義され、chunk 1 以降に進める構造的緊張は output と同型である。さらに WASAPI-native path では chunk 0 の backend-measured capture provenance と chunk 1 以降の synthesized capture estimate の区別が現行 provenance label だけでは表れない可能性がある。

ただし rf#1118 の measured evidence は output path のみであり、input path の user-visible regression は未測定である。したがって input production semantics 修正は Deferred、measured attribution は NotRun とする。round-trip input timestamp regression gate は既有だが、本 slice ではその gate を緩めない。

## 事実・推論・未解決

### 事実

- 新実装では同一 backend callback 由来の分割 chunk が同じ `callback` を保持する。
- `playback` は chunk 先頭 frame offset 分だけ進む。
- deterministic test で backend raw monotonic input から consumer-visible callback backward jump は発生しなかった。
- input path production semantics は変更していない。
- 上記 canonical verification は exit 0 だった。

### 推論

- attribution slice で確立した adapter 原因層の backward jump 機構は、`callback` への chunk-start offset 加算を除去することで構造的に消える。
- rf1034 oracle は strict `<` の regression を数え、同値繰り返しを regression としないため、oracle を緩めずに新契約と整合する。

### 未解決

- provisioned rf1034 baseline case の複数回連続 run で effective regressions 0 となるか。
- upstream SysVAD と R05-R07 の比較結果。
- input path に同型の実害があるか、および input `capture` provenance をどう扱うか。
- 旧 artifact の全 regression event が同じ原因層だったか。

本実験は Issue close の根拠としては使わない。
