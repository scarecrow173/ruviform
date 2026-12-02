---
id: "IMPLIR-Rf1118AdapterChunkAttribution01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 adapter chunk timestamp attribution 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
    - "docs/designs/rf1118-adapter-chunk-attribution.md"
  verifies:
    - "docs/test-specs/rf1118-adapter-chunk-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 adapter chunk timestamp attribution 実装記録

## 実装内容

本 slice は diagnostic/attribution slice である。実装したものは決定的単体テスト、artifact analyzer、解析済み evidence の 3 系統であり、production 修正ではない。

### 決定的単体テスト

`crates/ruviform-audio-device/src/stream.rs` に `tests::output_callback_state_close_backend_callbacks_can_reverse_chunk_timestamps` を追加した。テストは `DataCallbackState` に対し、monotonic な backend raw timestamp を持つ 2 回の backend callback を直接与える。

- 1 回目: 1056 frames、callback/playback = 764,718,593,000 ns
- 2 回目: 480 frames、callback = 764,728,812,800 ns、playback = 764,750,812,800 ns
- capacity: 480 frames、channels: 2、sample rate: 48,000 Hz

consumer 観測 frames `[480, 480, 96, 480]`、callback timestamps `[764718593000, 764728593000, 764738593000, 764728812800]` ns、delta `-9780200` ns を固定する。このテストは backward jump を禁止しない。現行の診断挙動を pin し、production semantics を変更しない。

### artifact analyzer

`evidence/rf1118/analyze_adapter_chunk_attribution.py` を追加した。標準 Python library のみを使い、download 済み artifact を読み取る。入力は run 46988650530 の CPAL WASAPI probe artifact、旧 run 46712402863 の render-only baseline stage log、旧 run 45952355037 の roundtrip output stage logである。download artifact は変更しない。

出力先は `evidence/rf1118/adapter-chunk-attribution/` で、次の 3 ファイルを生成する。

- `adapter-chunk-attribution.json` — schema `rf1118-adapter-chunk-attribution/v1`
- `run46988650530-correlation.md` — CPAL write window と adapter callback の対応表
- `old-run-correlation.md` — 旧 regression event の pattern 照合表

analyzer は CPAL `frames_written` window と adapter `supply_frame_cursor` / frame count を順序対応付けし、focus regression 周辺の CPAL process ordinal を抽出する。旧 run については write window がないため、正確な +10ms split、100µs 未満の split host interval、連続 supply cursor、+10ms 未満の次 base、backstep 一致を pattern correlation として記録する。

### evidence

生成済み evidence は `evidence/rf1118/adapter-chunk-attribution/` にある。run 46988650530 artifact 15663388268、digest `sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016`、head `00df0933ac1c60b84d361c015a4fe043965a3d37` を正とする。旧 artifact の provenance も JSON に記録した。人間向け索引は `evidence/rf1118/adapter-chunk-attribution.md` に記録する。

## 変更しなかったもの

本 slice では次を変更していない。

- production timestamp semantics、adapter 本体制御フロー、timestamp 合成式
- 公開 Clock API、`OutputTimestamp` / `OutputCallbackInfo` の公開契約
- consumer oracle、consumer harness の Pass/Fail 判定
- driver、WASAPI 直接実装、CPAL/vendor 実装
- clamp、smoothing、monotonicize、fresh-QPC 置換
- docs index
- input path の measured attribution や修正

`stream.rs` への変更は test module 内の決定的テスト追加であり、`map_output_timestamp`、`write_interleaved`、`chunk_timestamp_info` の production 挙動を変更するものではない。

## 検証

canonical 入口で実施した。

- `mise run test ruviform-audio-device`: exit 0
  - `stream::tests::output_callback_state_close_backend_callbacks_can_reverse_chunk_timestamps`: pass
  - package tests / integration tests / doctests も exit 0

artifact analyzer 自体は本 documentation 作業では再実行していない。生成済み JSON と Markdown の内容を読み、test-spec の固定 provenance・件数・対応表と照合した。`.tmp-rf1118-artifacts/` は download 済み入力であり、編集対象に含めていない。

## 残課題

- 将来設計案 A〜E の採択と公開契約 revision
- input path に対する measured evidence の取得
- 旧 regression event の直接証明可能性の評価
- production 修正後の consumer oracle 再評価
