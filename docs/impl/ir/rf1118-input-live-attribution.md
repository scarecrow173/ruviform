---
id: "IMPLIR-Rf1118InputLiveAttribution01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 input live attribution evidence 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-input-live-attribution.md"
    - "docs/designs/rf1118-input-live-attribution.md"
  verifies:
    - "docs/test-specs/rf1118-input-live-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input live attribution evidence 実装記録

## 実装範囲

- `crates/ruviform-audio-test/tests/os_endpoint.rs` に input 側の allocation-free instrumentation を追加した。
- `crates/ruviform-audio-device/tests/mock_input_backend.rs` に capture/frame position を報告しない backend の integration fixture を追加した。
- `.github/workflows/virtual-audio-driver-probe.yml` は変更しなかった。既存 leg の `--nocapture` stderr artifact に input rows が入るためである。

## os_endpoint.rs

`InputTimestampEvent` は callback instant、capture instant、frame position、frames、epoch、backend interval、regression backstep、host monotonic timestamp、host interval、capture interval、capture latency を保持する。`InputTimestampInstrument` は既存 `TimestampEpochClassifier` を内包し、入力 callback の atomic bounded slots、host monotonic 観測、capture/frame position presence counter、overlap counterを追加する。RT path は固定長 atomic store と compare_exchange のみを使い、Mutex 獲得、heap allocation、stderr 出力を行わない。

control thread は bounded slots を copy して次の rows を出す。

- `roundtrip_input_timestamp_summary`
- `roundtrip_input_timestamp_event`
- `roundtrip_input_timestamp_regression_diag`
- `roundtrip_input_timestamp_log`

roundtrip failure path では input diagnostics を output diagnostics より先に出す。output/render rows の tag は変更していない。repeat callback は regression として数えない classifier 契約を unit test で pin した。regression diagnostic も control-thread projection であり、oracle には使わない。

## mock_input_backend.rs

`cpal_no_position_split_chunks_keep_none_boundaries_end_to_end` は fake input backend から public input stream、bounded handoff consumer までを通す。最初の 3 delivery は同一 callback instant を共有する split chunk を模し、`capture=None` / `frame_position=None` を返す。結果として frames `[480, 480, 96, 480]`、callback instant `[invocation, invocation, invocation, next_invocation]`、capture/frame position の None 境界、drop/starve/in-flight counter を固定する。

## 変更しなかった範囲

production timestamp 契約、output path、CPAL/vendor/driver、upstream SysVAD build、capture provenance、consumer repository、docs index、Issue は変更または更新していない。

## 残余

- provisioned virtual endpoint の live EXT-L3 は Worker local では NotRun。merge SHA に対する最終 2 run は Coordinator が実行する。
- upstream SysVAD build、xrun/device-loss fault、capture provenance 再分類、consumer evidence は Deferred。
- docs index は Coordinator が統合時に整備する。
