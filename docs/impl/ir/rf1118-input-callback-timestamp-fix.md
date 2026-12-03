---
id: "IMPLIR-Rf1118InputCallbackTimestampFix01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 input callback timestamp contract fix 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-input-callback-timestamp-fix.md"
    - "docs/designs/rf1118-input-callback-timestamp-fix.md"
  verifies:
    - "docs/test-specs/rf1118-input-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 input callback timestamp contract fix 実装記録

## 実装内容

### input timestamp 合成

`crates/ruviform-audio-device/src/convert.rs::chunk_input_timestamp_info` を修正した。同一 backend input packet から分割された chunk では `InputTimestamp.callback` を元の backend invocation instant のまま共有し、`capture` だけに `frame_offset * 1e9 / sample_rate` ns の整数オフセットを加算する。`frame_position` は従来どおり chunk の frame offset 分進める。clamp、smoothing、monotonicize、fresh-QPC 置換は追加していない。

`capture` の `checked_add` 失敗時は、その chunk の元 capture instant を保持する。`callback` は加算対象ではないため、この fallback の影響を受けない。`capture: None` と `frame_position: None` は `None` のまま維持し、capture provenance は入力値のまま返す。公開型と公開 API 形状は変更していない。

`read_interleaved` 内のコメント、`chunk_input_timestamp_info` の rustdoc、`InputCallbackState::sample_rate` のコメントを更新し、進行するのは capture-side media timing であり backend invocation instant ではないことを明記した。

### deterministic regression test

`crates/ruviform-audio-device/src/stream.rs::tests::input_callback_state_close_backend_callbacks_can_reverse_consumer_callback` を `input_callback_state_split_chunks_share_backend_invocation_instant` へ更新した。1056 frames / capacity 480 frames / 48 kHz の backend input と、近接した 480 frames の次 backend input を与える。consumer 観測は frames `[480, 480, 96, 480]`、callback timestamps `[764730593000, 764730593000, 764730593000, 764740812800]` ns、capture timestamps `[764708593000, 764718593000, 764728593000, 764730593000]` ns、frame positions `[1000, 1480, 1960, 2056]` を固定する。callback series は非減少で、capture/frame_position だけが chunk position に従って進む。

`convert.rs` の input per-chunk timestamp tests も新契約へ更新した。`read_interleaved_chunks_when_frames_exceed_capacity` は callback 不変と capture 0/83,333/166,666 ns を確認する。`chunk_input_timestamp_info_shifts_capture_not_callback` は callback 不変、capture progression、provenance/clock domain 維持、frame position progression を確認する。`chunk_input_timestamp_info_overflow_keeps_original` は capture overflow fallback と frame position saturation を確認する。

新規に `chunk_input_timestamp_info_preserves_unreported_capture_and_position` を追加し、split chunk でも `capture: None` と `frame_position: None` を `Some` へ変えないことを固定した。

### 契約文書

本 slice 用の spec/design/test-spec を追加した。output と input の責務分離を、output では `callback`/`playback`、input では `callback`/`capture`/`frame_position` として揃えて記述した。consumer が media position を必要とする場合に `callback` を使わないことを明記した。共有の `docs/specs/chunk-timestamp-synthesis.md` と `docs/test-specs/chunk-timestamp-contracts.md` は output 契約の正本として既に revision 済みであり、本 worker の編集範囲外なので変更していない。

## 変更しなかったもの

- output path production semantics
- `InputTimestamp` / `InputCallbackInfo` / `TimestampProvenance` / 公開 API 形状
- capture provenance label の再分類
- driver、CPAL/vendor、consumer repository、upstream SysVAD
- consumer harness の Pass/Fail oracle、startup grace、許容逆行幅
- timestamp clamping、smoothing、monotonicize、fresh-QPC 置換
- docs index

## 検証

canonical 入口で実施した。OS は Windows x64 である。

| command | exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 91、mock integration 16、doctest 6。対象 regression test pass |

vendored CPAL に既存の dead-code / unused warning が出るが、本 slice の変更ではないため抑制も修正もしていない。lint は `-D warnings` lane として exit 0 だった。

補助的な TDD 確認として、修正前に `mise run test ruviform-audio-device input_callback_state_split_chunks_share_backend_invocation_instant --lib` を実行し、期待 series `[764730593000, 764730593000, 764730593000, 764740812800]` に対して現行実装が `[764730593000, 764740593000, 764750593000, 764740812800]` を返して exit 101 になることを確認した。修正後は同じ test が pass した。

## 残課題

- CPAL no-position integration impact の確認
- live input backend / provisioned audio path / Windows EXT-L3 evidence
- upstream SysVAD comparison / R05-R07
- capture provenance model の再分類を要するかの公開契約判断
- docs index の整備（Coordinator が統合時に実施）
