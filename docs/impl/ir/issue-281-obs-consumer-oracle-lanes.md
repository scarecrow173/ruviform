---
id: "IMPL-281OBS007"
type: "impl"
status: "final"
title: "Issue #281 OBS consumer oracle lanes — implementation record"
created: "2026-11-30"
updated: "2026-11-30"
owners: ["scarecrow173"]
relations:
  source:
    - "docs/specs/issue-281-obs-consumer-oracle-lanes.md"
    - "docs/designs/issue-281-obs-consumer-oracle-lanes.md"
    - "docs/test-specs/issue-281-obs-consumer-oracle-lanes.md"
  implements:
    - "docs/tasks/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — implementation record

## 実装内容

`.github/workflows/consumer-verify.yml` に OBS consumer oracle lane を追加した。AudioLens job は `crates/al-cli/tests/observability.rs` と `crates/al-cli/tests/obs_noninterference.rs` を probe し、存在時に `mise run test al-cli --test observability` と `mise run test al-cli --test obs_noninterference` を実行する。Synvelis job は `crates/synvelis-app/tests/logging.rs` を probe し、存在時に `mise run test synvelis-app --test logging` を実行する。

record step は file 存在時の run outcome、file 不在の owner 付き `not_run`、probe 未完了の probe outcome を分ける。SV PCM/RT/Project non-interference oracle は canonical file/command 未定義として command `-` の static owner `not_run` 行にした。rf628 lane、GUI lane、tuple guard、trigger、summary contract は変更していない。

`ci/consumer-verify/tests/consumer-verify-yml-contract.test.mjs` には canonical path/command、独立性、3 分岐、owner、代用禁止、oracle-only schema tail、doc chain 対応の contract を追加した。rf628 oracle の fixture_version contract は維持し、OBS lane では fixture_version を記録しない例外を exact string で許可した。

## 証拠上の境界

OBS lane の Case spec は `resolved_ruviform_sha` と `oracle` を持つ。`expected` / `observed` は machine-readable emitter/ingest が未接続なので記録しない。`fixture_version` は OBS canonical test が versioned fixture を利用していることを確認できないため記録しない。

local contract test green は実 lane Pass ではない。workflow_dispatch 実走と exact tuple 採取は merge 後の Coordinator gate であり、本 implementation record では `NotRun` として扱う。

## 検証記録

実行した検証・exit code・未実施項目の正本は `evidence/rf281/obs-consumer-oracle-lanes.md` に記録する。

## 2026-12-09 follow-on: per-case ingest

後続 slice で `.github/workflows/consumer-verify.yml` と `ci/consumer-verify/evidence.mjs` に strict JSONL emitter artifact の ingest を追加した。lane-level `expected` / `observed` / `fixture_version` は従来どおり推測せず、emitter 供給値だけを additive `case_results` に保存し、aggregate では `obsCases` に flatten する。本ファイルの初回実装記録は lane wiring slice の履歴であり、現在の ingest contract の正本は `docs/specs/issue-281-obs-consumer-oracle-lanes.md` の per-case contract 節と `evidence/rf281/obs-per-case-ingest.md` とする。
