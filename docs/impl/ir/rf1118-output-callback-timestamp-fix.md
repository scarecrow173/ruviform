---
id: "IMPLIR-Rf1118OutputCallbackTimestampFix01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 output callback timestamp contract fix 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
  verifies:
    - "docs/test-specs/rf1118-output-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 output callback timestamp contract fix 実装記録

## 実装内容

### output timestamp 合成

`crates/ruviform-audio-device/src/convert.rs::chunk_timestamp_info` を修正した。同一 backend callback から分割された chunk では `OutputTimestamp.callback` を元の backend invocation instant のまま共有し、`playback` だけに `frame_offset * 1e9 / sample_rate` ns の整数オフセットを加算する。`playback` の `checked_add` 失敗時は、その chunk の元 playback instant を保持する。clamp、smoothing、monotonicize、fresh-QPC 置換は追加していない。

`write_interleaved` 内のコメントと `chunk_timestamp_info` の rustdoc を更新し、合成 playback が backend-measured per-chunk instant ではなく buffer position からの推定であること、consumer が `callback` を media position として使うべきではないことの前提を明記した。公開型と公開 API 形状は変更していない。

### deterministic regression test

`crates/ruviform-audio-device/src/stream.rs::tests::output_callback_state_split_chunks_share_backend_invocation_instant` を、1056 frames / capacity 480 frames / 48 kHz の backend callback と、近接した 480 frames の次 backend callback を与える regression test へ更新した。consumer 観測は frames `[480, 480, 96, 480]`、callback timestamps `[764718593000, 764718593000, 764718593000, 764728812800]` ns、playback timestamps `[764730593000, 764740593000, 764750593000, 764750812800]` ns を固定する。callback series は非減少で、playback だけが +0/+10/+20 ms 進む。

`convert.rs` の output per-chunk timestamp tests も新契約へ更新した。`write_interleaved_offsets_only_playback_per_chunk` は callback 不変と playback 0/83,333/166,666 ns を確認し、`write_interleaved_playback_add_overflow_keeps_original` は playback overflow fallback と callback 不変を確認する。`playback: None` 維持と単一 chunk 不変の既存テストはそのまま pass した。

### 契約文書

`docs/specs/chunk-timestamp-synthesis.md` と `docs/test-specs/chunk-timestamp-contracts.md` を 2026-12-03 の契約 revision として更新した。旧「callback/playback の両方へ同量適用」規則のうち `callback` 加算を取り消し、`playback` 加算は維持すること、`callback` を media position として使わないことを明記した。あわせて本 slice 用の spec/design/test-spec を追加した。

## input path 調査

input path では `read_interleaved` / `chunk_input_timestamp_info` が output と同型に `callback` と `capture` の双方へ chunk offset を加算し、`frame_position` を進める。input の `callback` rustdoc は host-observed delivery instant と定義されており、構造上は同じ契約緊張がある。

一方、input では `capture` が frame 0 の media capture timing を直接表し、chunk 先頭へ進める意味を持つ。また WASAPI-native path では chunk 0 の backend-measured capture と chunk 1 以降の synthesized capture が同じ provenance label を共有しうるという、output にない論点がある。rf#1118 の measured evidence は output path に限定され、input path の実害は未測定である。したがって本 slice では input production semantics を変更せず、measured attribution を NotRun、input 契約修正を Deferred とした。

## 変更しなかったもの

- `OutputTimestamp` / `OutputCallbackInfo` / 公開 API 形状
- input path production semantics
- consumer harness の Pass/Fail oracle、startup grace、許容逆行幅
- driver、CPAL/vendor、consumer repository
- timestamp clamping、smoothing、monotonicize、fresh-QPC 置換
- docs index
- upstream SysVAD 比較

`crates/ruviform-audio-test/tests/os_endpoint.rs` と `crates/ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs` の oracle/解析ロジックは変更しなかった。monotonic non-decreasing oracle は同値繰り返しを regression としないため、修正後契約と矛盾しない。probe の interval/lead/model residual は raw diagnostic 値として意味が変わりうるが、Pass/Fail gate ではなく、今回の semantics を隠す必要もない。

## 検証

canonical 入口で実施した。

| command | exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 89、integration 16、doctest 6。対象 regression test pass |
| `mise run check ruviform-audio-test` | 0 | Pass |
| `mise run lint ruviform-audio-test` | 0 | Pass |
| `mise run test ruviform-audio-test` | 0 | Pass。cpal probe unit 4 pass / EXT-L3 1 ignored、native probe unit 3 pass / EXT-L3 1 ignored、os_endpoint unit 40 pass / 3 ignored |

vendored CPAL に既存の dead-code warning が出るが、本 slice の変更ではないため抑制も修正もしていない。

## 残課題

- merge 後の provisioned rf1034 baseline 複数回 run で effective regressions 0 を確認する統合検証
- Windows EXT-L3 evidence、upstream SysVAD 比較、R05-R07
- input path measured attribution と契約修正の判断
- docs index の整備（Coordinator が統合時に実施）
