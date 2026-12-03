---
id: "IMPLIR-Rf1118InputChunkAttr01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 input chunk timestamp attribution 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-input-chunk-attribution.md"
    - "docs/designs/rf1118-input-chunk-attribution.md"
  verifies:
    - "docs/test-specs/rf1118-input-chunk-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input chunk timestamp attribution 実装記録

## 実装内容

本 slice は production semantic の修正を行わず、deterministic attribution fixture と日本語文書を追加した。変更した production ファイルはなく、`crates/ruviform-audio-device/src/convert.rs` の timestamp synthesis 実装は現行のままである。

`crates/ruviform-audio-device/src/stream.rs` に `input_callback_state_close_backend_callbacks_can_reverse_consumer_callback` を追加した。1056 frames / capacity 480 frames / 48 kHz の backend input callback と、近接した 480 frames の次 backend input callback を `InputCallbackState` に与え、consumer が受け取る frames、`callback`、`capture`、provenance、`frame_position` を固定する。raw backend input の `callback` と `capture` は test 内で単調であることを assertion している。

fixture の観測値は次のとおりである。

- consumer frames: `[480, 480, 96, 480]`
- consumer callback: `[764730593000, 764740593000, 764750593000, 764740812800]` ns
- consumer callback delta item 3 → 4: `−9,780,200` ns
- consumer capture: `[764708593000, 764718593000, 764728593000, 764730593000]` ns
- consumer frame position: `[Some(1000), Some(1480), Some(1960), Some(2056)]`
- provenance: 4 件とも `Carried`

この test は現行の不利な挙動を pin する attribution oracle であり、production 修正後の望ましい series を規定するものではない。

## 文書化した契約

`docs/specs/rf1118-input-chunk-attribution.md` に現行 input synthesis 契約を固定した。`InputTimestamp.callback` は host-observed delivery instant、`capture` は frame 0 の capture media timing、`frame_position` は backend report に基づく frame 0 position である。`read_interleaved` / `chunk_input_timestamp_info` は nonzero frame offset chunk に対し `callback` と `capture` の双方へ frame-time offset を加算し、provenance を変えない。

`docs/designs/rf1118-input-chunk-attribution.md` に first broken layer、cause、trigger candidate、propagated effect、production 修正の最小方向を残した。必要方向は、split chunk の `callback` を backend invocation instant のまま共有し、media timing である `capture` と `frame_position` だけを進め、nonzero offset chunk の synthesized capture provenance を正直に扱うことである。実装は後続 slice に残す。

`docs/test-specs/rf1118-input-chunk-attribution.md` に deterministic fixture の入力・出力・分類 oracle を記録した。`evidence/rf1118/input-chunk-attribution.md` に measured values と canonical verification を、静的 consumer impact を `evidence/rf1118/input-chunk-consumer-impact.svg` に残した。

## 変更しなかったもの

- input production semantics
- `InputTimestamp` / `InputCallbackInfo` / `TimestampProvenance` / 公開 API 形状
- `convert.rs` の timestamp synthesis 実装
- timestamp clamping、smoothing、monotonicize、fresh-QPC 置換
- driver、CPAL/vendor、consumer repository
- EXT-L3 workflow、upstream SysVAD、Issue close
- docs index

## 検証

canonical 入口で実施した。

| command | exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 90、mock integration 16、doctest 6。対象 attribution test pass |

vendored CPAL に既存の dead-code / unused warning が出るが、本 slice の変更ではないため抑制も修正もしていない。

## 残課題

- production input contract correction の設計確定と実装
- nonzero offset chunk の capture provenance をどう表すかの consumer compatibility 判断
- live input backend / EXT-L3 evidence。capture regression は No measured regression のまま
- CPAL no-position path での integration consumer impact
- upstream SysVAD comparison
- docs index の整備（Coordinator が統合時に実施）
