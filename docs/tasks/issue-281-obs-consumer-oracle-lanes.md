---
id: "TASK-281OBS005"
type: "task"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — タスク分解"
created: "2026-11-30"
updated: "2026-11-30"
owners: ["scarecrow173"]
relations:
  source:
    - "docs/plans/issue-281-obs-consumer-oracle-lanes.md"
  implements:
    - "docs/plans/issue-281-obs-consumer-oracle-lanes.md"
  implemented-by:
    - "docs/test-specs/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — タスク分解

## T1: canonical map の固定

consumer repo の既存 test file、mise task、fixture 利用、machine-readable emitter の有無を調べ、canonical lane map を固定する。SV non-interference oracle は canonical test 未定義として static owner `not_run` を採用する。

## T2: workflow wiring

AudioLens job に `observability`・`obs_noninterference` の probe/run/record を追加し、Synvelis job に `logging` の probe/run/record と non-interference static row を追加する。trigger、rf628 lane、GUI lane、tuple guard、summary contractは変更しない。

## T3: contract test

canonical path/command、3 分岐、fetch+probe gate、owner、代用禁止、oracle-only schema tail、doc chain 対応を contract test に追加する。既存 contract の期待を弱めず、rf628 fixture contract は維持する。

## T4: 文書・証跡

discovery/spec/design/plan/task/test-spec/impl IR を日本語で作成し、development-environment に canonical map と検証範囲を追記する。evidence は `evidence/rf281/obs-consumer-oracle-lanes.md` 1 file に集約する。

## T5: 検証と PR

指定された検証を実行し、OS・command・exit code・結果を記録する。未実施の workflow_dispatch 実走、exact tuple、3OS/Windows GUI-L2/EXT-L3、SV full oracle を `NotRun` と理由付きで残す。PR 本文では local 検証と統合検証を分離し、docs index は Coordinator が統合時に整備する旨を明記する。
