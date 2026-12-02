---
id: "TESTSPEC-Rf1131DetachReceipt01"
type: "test-spec"
status: "proposed"
title: "rf#1131 L1 endpoint detach receipt テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1131"
  verifies:
    - "docs/specs/rf1131-l1-detach-receipt.md"
metadata:
  issue: 1131
---

# rf#1131 L1 endpoint detach receipt テスト仕様

## 検証レベル

headless OS-L1 の unit/integration coverageである。real GUI、市販 plugin、Synvelis 側 matrix 更新は対象外。local lane の成功は統合受入ではなく、merge 後 main SHA の必須 CI が統合検証である。

## oracle matrix

| oracle | test | 独立した観測根拠 |
| --- | --- | --- |
| success | `success_requires_exact_leg_return_before_destroy` | pending → endpoint drop → query drain → `Success`、destroy 後も terminal |
| failure | `destroy_before_return_is_failure_and_post_destroy_return_is_not_success` | endpoint 生存中に destroy → `Failure(DestroyedBeforeReturn)`、post-destroy drop で不変 |
| same-generation re-attach | `same_generation_reattach_has_distinct_receipts` | query なし再 attach でも旧 token が `Success`、2 token の attach sequence が不一致 |
| explicit finalize | `finalize_before_return_closes_the_observation_window` | pending finalize → `Unobserved(FinalizedBeforeReturn)`、後の drop で不変 |
| wrong instance | `wrong_instance_wrong_generation_foreign_and_forged_tokens_are_not_success` | slot を組み替えた token が `Unknown` |
| wrong generation | 同上 | generation を組み替えた token が `Unknown` |
| foreign/forged | 同上 | host run mismatch が `ForeignToken`、未発行 sequence が `UnknownToken` |
| expired | `bounded_retention_evicts_to_expired` | capacity+1 件の実 attach で最初の実発行 tokenが `Expired` |
| bridge production attach | `production_attach_exposes_l1_detach_token_and_node_drop_completes_it` | production `attach()` → control token → node drop → host receipt `Success` |
| RT regression | 既存 `rt_endpoint_*` / `rt_l1_endpoint_*` lane | endpoint process/arm drain が allocation-free であることを継続 |

対象ファイル:

- `crates/ruviform-plugin-host/tests/l1_detach_receipt.rs`
- `crates/ruviform-audio-plugin-bridge/tests/detach_receipt.rs`
- RT regression は既存 `crates/ruviform-plugin-host/src/endpoint.rs` の RT lane を流用する

## canonical lane

| lane | expected |
| --- | --- |
| `mise run fmt-check` | exit 0 |
| `mise run check ruviform-plugin-host` | exit 0 |
| `mise run lint ruviform-plugin-host` | exit 0 |
| `mise run test ruviform-plugin-host` | exit 0。cross-package `ruviform-plugin-l1-runner` は事前 build が必要な既存 harness 制約がある |
| `mise run check ruviform-audio-plugin-bridge` | exit 0 |
| `mise run lint ruviform-audio-plugin-bridge` | exit 0 |
| `mise run test ruviform-audio-plugin-bridge` | exit 0 |
| `mise run test-rt` | exit 0。今回の変更が RT callback へ allocation/blocking を加えていない regression 証拠 |

## negative oracle の注意

wrong instance/wrong generation は「正しい token を少し変えた値」で検証する。これは token の内部構成を production contract として公開する意味ではなく、host が exact match 以外を receipt 成功へ昇格しないことを確認する negative fixture である。

expired は real attach を capacity+1 回行う。疑似 ledger 操作ではなく、public attach/drop/query 経路だけで eviction を発生させる。
