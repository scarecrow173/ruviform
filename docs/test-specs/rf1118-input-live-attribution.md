---
id: "TESTSPEC-Rf1118InputLiveAttribution01"
type: "test-spec"
status: "proposed"
title: "rf#1118 input live attribution evidence テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-input-live-attribution.md"
  implements:
    - "docs/designs/rf1118-input-live-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input live attribution evidence テスト仕様

## 検証レベルと判定語彙

本 slice の deterministic lane は OS-L1 とする。provisioned virtual endpoint を必要とする live roundtrip は EXT-L3 であり、ローカルの未プロビジョン環境では `NotRun` と記録する。diagnostic 行は oracle ではなく、Pass/Fail は従来の capture oracle と effective regression count に従う。

## テストケース

| ID | レベル | 目的 | 判定 |
| --- | --- | --- | --- |
| input-repeat-not-regression | OS-L1 | 同一 callback instant の repeat callback は strictly decreasing ではないため regression にならないこと | raw/effective regression が 0、interval が `Some(0)` |
| input-instrument-no-position | OS-L1 | capture/frame position 非報告が `None` のまま event artifact に残ること | `capture_present=0`、`frame_position_present=0`、`capture_ns=none`、`frame_position=none` |
| input-instrument-attribution | OS-L1 | capture interval、capture latency、frame position、host interval が event artifact に残ること | 期待値または field presence が一致 |
| input-overlap | OS-L1 | overlapping callback が blocking なく観測されること | max active と overlap event counter が増加 |
| input-roundtrip-rows | OS-L1 | roundtrip tag/case/pair/epoch/frames/host/regression field を含むこと | event row の field 群が存在 |
| input-regression-diag | OS-L1 | regression diagnostic が epoch offset、reference、two-step、frame position、capture latency を保持すること | diagnostic row の field 群が存在 |
| capture-oracle-failure-diagnostics | OS-L1 | capture oracle failure でも input/output diagnostic rows が suppress されないこと | 両 leg の event row が存在 |
| cpal-no-position-split-fixture | OS-L1 integration | fake backend から consumer handoff まで `capture=None` / `frame_position=None` と split callback 共有を固定すること | frames、callback instant、None 境界、loss counterが期待どおり |
| live-input-roundtrip | EXT-L3 | provisioned backend の input artifact を merge SHA evidence として残すこと | Worker local では NotRun、Coordinator が merge 後に実行 |

## canonical verification

- `mise run fmt-check`
- `mise run check ruviform-audio-test`
- `mise run lint ruviform-audio-test`
- `mise run test ruviform-audio-test`
- `mise run check ruviform-audio-device`
- `mise run lint ruviform-audio-device`
- `mise run test ruviform-audio-device`

workflow は変更しないため actionlint 相当は `NotApplicable` とする。

## 非対象

upstream SysVAD build、xrun/device-loss fault 観測拡張、capture provenance 再分類、consumer evidence は本 slice では `Deferred` とする。Issue close は行わない。
