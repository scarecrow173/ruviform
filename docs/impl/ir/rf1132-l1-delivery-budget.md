---
id: "IMPLIR-Rf1132DeliveryBudget01"
type: "impl-record"
status: "proposed"
title: "rf#1132 L1 delivery budget oracle 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/designs/rf1132-l1-delivery-budget.md"
  verified-by:
    - "docs/test-specs/rf1132-l1-delivery-budget.md"
metadata:
  issue: 1132
---

# rf#1132 L1 delivery budget oracle 実装記録

## 実装したもの

- `l1-test-worker` に test-only の `--block-service-ms=N` knob を追加した。child service time を controlled にし、host RT callback へ blocking/allocation は追加していない。
- `crates/ruviform-plugin-host/tests/l1_delivery_budget_e2e.rs` に delivery-budget oracle を追加した。
- provenance から `Delivered/SubmitDropped/Missing/Rejected/Mismatch/Warmup/Unsupported` への mapping、measurement window coverage 判定、allowed deficit、attribution を実装した。
- 固定 block 長の `ProcessOutcomeReport.start` lookahead correction helper を実装し、warmup と非整列 position を correction 対象外にした。
- deterministic positive fixture、hung-child starvation negative fixture、controlled-service-time fixture を追加した。
- rf#1125 origin case の `real_test_plugin_l1_instrument_note_lifecycle` を CLAP/VST3 mirror で budget 語彙へ移行した。

## 主要な判断

1. delivered は `Observed` matched result に限定し、substituted output を数えない。
2. `SubmitDropped` は child 未到達の bounded flow control、`Missing` は child 到達後の horizon 内未観測として分けた。
3. `Missing > allowed_deficit` を starvation attribution とし、`SubmitDropped` の多さだけでは starvation と呼ばない。
4. coverage 不足を `NotRun`、分類不能/duplicate/補正不能を `Unsupported` にし、Pass に畳み込まないようにした。
5. budget evaluator は test-local に置き、production host/bridge API の意味を変えない。

## 変更ファイル

- `crates/ruviform-plugin-host/src/bin/l1-test-worker.rs`
- `crates/ruviform-plugin-host/tests/l1_delivery_budget_e2e.rs`
- `crates/ruviform-plugin-test-clap/tests/l1_real_test_plugin_e2e.rs`
- `crates/ruviform-plugin-test-vst3/tests/l1_real_test_plugin_e2e.rs`
- `docs/specs/rf1132-l1-delivery-budget.md`
- `docs/designs/rf1132-l1-delivery-budget.md`
- `docs/test-specs/rf1132-l1-delivery-budget.md`
- `docs/impl/ir/rf1132-l1-delivery-budget.md`
- `docs/impl/exp/rf1132-l1-delivery-budget.md`
- `evidence/rf1132/`

## 未対応

- production scheduler、RT host、bridge `ProcessOutcomeReport` API の変更。
- 全 ad hoc threshold の移行。
- Synvelis TIM-03/TIM-04 matrix の更新。
- docs index は Worker が編集せず、Coordinator が統合時に整備する。
