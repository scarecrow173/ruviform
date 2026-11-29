---
id: "TSPEC-281OBS006"
type: "test-spec"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — test specification"
created: "2026-11-30"
updated: "2026-11-30"
owners: ["scarecrow173"]
relations:
  source:
    - "docs/specs/issue-281-obs-consumer-oracle-lanes.md"
    - "docs/designs/issue-281-obs-consumer-oracle-lanes.md"
  implements:
    - "docs/specs/issue-281-obs-consumer-oracle-lanes.md"
  verifies:
    - "docs/specs/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — test specification

## Feature: OBS consumer oracle lane wiring

### Rule: canonical file と canonical command は workflow に固定される

AudioLens は `crates/al-cli/tests/observability.rs` に `mise run test al-cli --test observability`、`crates/al-cli/tests/obs_noninterference.rs` に `mise run test al-cli --test obs_noninterference` を対応づける。Synvelis は `crates/synvelis-app/tests/logging.rs` に `mise run test synvelis-app --test logging` を対応づける。

- Example: contract test は各 path が probe に現れ、各 command が workflow に現れることを検査する。
- Example: target 名は `observability`・`obs_noninterference`・`logging` として oracle field に入る。

### Rule: file 単位の probe→run→record を保持する

canonical file があれば run outcome を記録し、なければ owner 付き `not_run`、probe 未完了なら probe outcome を記録する。SV non-interference oracle は canonical file/command 未定義なので static owner `not_run` とする。

- Example: AL の 2 lane はそれぞれ 3 つの record 分岐を持つ。
- Example: SV logging は 3 つの record 分岐を持ち、SV non-interference は command `-` の static row である。
- Example: SV non-interference は `rf628_oracle`・`rf628_oracle_rt_alloc`・`test-rt`・`test-full` で代用されない。

### Rule: OBS lane は広い lane の成否に依存しない

run step は tuple 確立と fetch 成功、probe output を条件にする。`check`・`test` lane の outcome は条件に入れない。

- Example: contract test は OBS run if 条件に `steps.check.outcome` と `steps.test.outcome` がないことを検査する。

### Rule: evidence optional field は正直に記録する

`resolved_ruviform_sha` と `oracle` を記録し、`expected` / `observed` は記録しない。`fixture_version` は記録しない。これらは schema v2 で表現でき、schema 変更を必要としない。

- Example: OBS rows の Case spec は `|$RUVIFORM_REV|<oracle>` で終わり、`$FIXTURE_VER` を持たない。
- Example: rf628 rows は従来どおり `|$RUVIFORM_REV|rf628_oracle|$FIXTURE_VER` 系を保持する。

### Rule: local green を統合受入と混同しない

local contract test green は実 lane Pass ではない。workflow_dispatch 実走と exact tuple 採取は merge 後の Coordinator gate であり、この slice では `NotRun` と記録する。

## 検証コマンド

- `mise run test-ci-consumer-verify`
- `mise exec -- node --test ci/consumer-verify/`
- `mise exec -- actionlint .github/workflows/consumer-verify.yml`
- `mise exec -- prek run --all-files`
