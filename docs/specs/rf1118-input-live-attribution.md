---
id: "SPEC-Rf1118InputLiveAttribution01"
type: "spec"
status: "proposed"
title: "rf#1118 input live attribution evidence"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-input-live-attribution.md"
  references:
    - "docs/specs/rf1118-input-callback-timestamp-fix.md"
    - "docs/specs/rf1118-input-chunk-attribution.md"
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
metadata:
  issue: 1118
---

# rf#1118 input live attribution evidence

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の input live attribution slice の仕様を定める。先行する deterministic attribution と input callback timestamp contract fix は merge 済みである。本 slice は、provisioned roundtrip leg が残す input 側証拠を output 側と同じ粒度へ揃え、CPAL のように capture instant と frame position を報告しない backend の境界を integration fixture で固定する。Refs #1118。

production の timestamp 意味論、output path、CPAL/vendor/driver、upstream SysVAD build、capture provenance の公開契約、consumer repository は変更しない。観測用 instrumentation は test harness に限定する。repeat callback、すなわち split chunk が同一 backend invocation instant を共有して callback delta が 0 になる状態を regression としない現行 oracle 契約は維持する。

## 要求

1. roundtrip input callback ごとに、callback instant、capture instant、frame position、host monotonic timestamp、frames、epoch、callback interval、regression backstep を bounded slots に記録する。
2. input event artifact は `roundtrip_input_timestamp_event`、`roundtrip_input_timestamp_summary`、`roundtrip_input_timestamp_log`、および regression 発生時の `roundtrip_input_timestamp_regression_diag` を stderr evidence として出す。
3. strictly decreasing な callback instant だけを regression とする。同一 instant の repeat callback は regression に数えない。
4. capture と frame position を報告しない backend を模した integration fixture で、split chunk が callback instant を共有すること、`capture=None` が `None` のままであること、`frame_position=None` が合成されないことを固定する。
5. workflow は既存の os-endpoint-wiring leg を再利用する。input 観測は stderr artifact として既存 log に入るため、workflow 変更は行わない。
6. upstream SysVAD build、xrun/device-loss fault 観測拡張、capture provenance 再分類、consumer evidence、Issue close は本 slice の非目標とし、NotRun または Deferred として記録する。

## 受入条件

- input roundtrip artifact に、要求した event-level field が残る。
- no-position integration fixture が callback 共有、`capture=None`、`frame_position=None`、split chunk の意味を固定する。
- canonical verification が Pass する。workflow を変更しないため actionlint 相当は NotApplicable とする。
- merge 後の最終 EXT-L3 2 run は Coordinator が対象 merge SHA に対して実行する。Worker は branch validation run を必須としない。

## 非目標

- production timestamp 契約の変更
- output path の変更
- CPAL/vendor/driver の変更
- upstream SysVAD build と比較
- xrun/device-loss fault injection の拡張
- capture provenance 公開契約の再分類
- consumer repository の変更
- Issue close
