---
id: "PLAN-281OBS004"
type: "plan"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — 実装計画"
created: "2026-11-30"
updated: "2026-11-30"
owners: ["scarecrow173"]
relations:
  source:
    - "docs/designs/issue-281-obs-consumer-oracle-lanes.md"
  implements:
    - "docs/designs/issue-281-obs-consumer-oracle-lanes.md"
  implemented-by:
    - "docs/tasks/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — 実装計画

## 実施順序

1. 最新 `origin/main` を fetch し、base SHAと open PR の編集範囲重複を確認する。
2. rf628 lane・evidence schema・consumer canonical test の現状を調べ、canonical lane map を固定する。
3. contract test に OBS lane の structural contract を先に追加し、欠落を確認する。
4. workflow に probe→run→record lane を追加する。SV non-interference は static owner `not_run` にとどめる。
5. doc chain・development-environment・evidence を整備する。
6. 指定された検証コマンドを実行し、exit code と未実施項目を evidence に記録する。
7. 最終検証前に最新 main を取り込み、差分がなければその SHA を記録する。

## 変更境界

変更するのは workflow、workflow contract test、開発環境リファレンス、Issue #281 の doc chain、`evidence/rf281/obs-consumer-oracle-lanes.md` に限定する。ruviform crates、Cargo manifest/lockfile、mise task、consumer repo、evidence schema、docs index は変更しない。

schema v2 で表現できない、canonical test の前提が崩れる、または既存 contract を弱めないと実装できない場合は、実装を広げず停止して Coordinator へ報告する。

## 検証方針

ローカル検証は workflow/contract test/doc の変更範囲に比例させる。canonical command は `mise run test-ci-consumer-verify` とし、workflow 構造は actionlint、衛生チェックは prek で行う。`node --test ci/consumer-verify/` は mise task が呼ぶ同一内容の補助証拠として記録する。

workflow_dispatch 実走と exact tuple 採取は merge 後の Coordinator gate なので、本 slice では `NotRun` と記録する。local contract test green を実 lane Pass に読み替えない。
