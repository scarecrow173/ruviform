---
id: "TESTSPEC-Rf1132DeliveryBudget01"
type: "test-spec"
status: "proposed"
title: "rf#1132 L1 delivery budget oracle テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1132"
  verifies:
    - "docs/specs/rf1132-l1-delivery-budget.md"
  implements:
    - "docs/designs/rf1132-l1-delivery-budget.md"
metadata:
  issue: 1132
---

# rf#1132 L1 delivery budget oracle テスト仕様

## 検証レベル

headless OS-L1 の host integration coverage である。production RT host の変更はなく、RT performance contract の緩和もない。real ABI lane は `#[ignore]` 付きの既存 opt-in lane であり、通常の host test と分ける。

## oracle matrix

| oracle | test | 独立した観測根拠 |
| --- | --- | --- |
| vocabulary/attribution | `delivery_budget_oracle_distinguishes_backpressure_late_discard_and_starvation` | 合成 observation series で `SubmitDropped`、許容内 `Missing`、budget 超過 `Missing` を区別 |
| lookahead correction | `corrected_report_start_subtracts_lookahead_in_fixed_block_units` | physical start から fixed-frame source start を計算し、warmup/非整列を unsupported |
| positive delivery | `delivery_budget_observed_pcm_matches_independent_oracle` | barrier 後の `Observed` provenance と `0.5 × input[call-2]` の bit-exact PCM |
| starvation negative | `delivery_budget_hung_child_is_starvation_not_backpressure` | hung child で `Missing > allowed_deficit` が starvation、`SubmitDropped` と区別 |
| controlled service time | `delivery_budget_controlled_service_time_still_matches_pcm_oracle` | `--block-service-ms=2` でも barrier 下の exact PCM/provenance が維持される |
| rf#1125 origin migration | `real_test_plugin_l1_instrument_note_lifecycle`（CLAP/VST3 mirror） | warmup 後 10 opportunities、allowed deficit 6、matched output determinism |

対象ファイル:

- `crates/ruviform-plugin-host/tests/l1_delivery_budget_e2e.rs`
- `crates/ruviform-plugin-host/src/bin/l1-test-worker.rs`
- `crates/ruviform-plugin-test-clap/tests/l1_real_test_plugin_e2e.rs`
- `crates/ruviform-plugin-test-vst3/tests/l1_real_test_plugin_e2e.rs`

## canonical lane

| lane | expected |
| --- | --- |
| `mise run fmt-check` | exit 0 |
| `mise run check ruviform-plugin-host` | exit 0 |
| `mise run lint ruviform-plugin-host` | exit 0 |
| `mise run test ruviform-plugin-host` | exit 0。cross-package runner を必要とする既存 harness 制約が出た場合は evidence に区別して記録する |
| `mise run test-l1-real-plugin` | real ABI lane を変更したため実行する。環境/artifact 不足なら NotRun と理由を記録し、Pass にしない |
| `mise run check/test ruviform-plugin-test-clap` | real ABI mirror を変更した範囲で実行する |
| `mise run check/test ruviform-plugin-test-vst3` | real ABI mirror を変更した範囲で実行する |

## NotRun/Unsupported の扱い

window coverage が足りない synthetic case は `NotRun` を期待する。duplicate や分類不能 observation は `Unsupported` を期待する。どちらも Pass の代替ではない。

real ABI lane は fixture cdylib と runner binary を必要とする。artifact 不在で lane を実行できない場合、結果は Pass ではなく NotRun である。環境が lane を実行できない場合も Unsupported/NotRun を明示する。

## negative oracle の注意

hung-child test は時間で child を待たない。provenance/counter の構造的な分布を使い、`SubmitDropped` が存在しても starvation attribution は `Missing` budget 超過に由来することを確認する。teardown は wedged control plane に成功応答を要求せず、host の defined kill/Failed convergence/destroy を使う。
