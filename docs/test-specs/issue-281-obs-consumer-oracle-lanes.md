---
id: "TSPEC-281OBS006"
type: "test-spec"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — test specification"
created: "2026-11-30"
updated: "2026-12-05"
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

AudioLens は `crates/al-cli/tests/observability.rs` に `mise run test al-cli --test observability`、`crates/al-cli/tests/obs_noninterference.rs` に `mise run test al-cli --test obs_noninterference` を対応づける。Synvelis は `crates/synvelis-app/tests/logging.rs` に `mise run test synvelis-app --test logging`、`crates/synvelis-app/tests/obs_noninterference.rs` に `mise run test synvelis-app --test obs_noninterference` を対応づける。

- Example: contract test は各 path が probe に現れ、各 command が workflow に現れることを検査する。
- Example: target 名は `observability`・`obs_noninterference`・`logging` として oracle field に入る。

### Rule: file 単位の probe→run→record を保持する

canonical file があれば run outcome を記録し、なければ owner 付き `not_run`、probe 未完了なら probe outcome を記録する。SV non-interference oracle も static row ではなく、この 3 分岐に接続する。

- Example: AL の 2 lane はそれぞれ 3 つの record 分岐を持つ。
- Example: SV の logging と non-interference はそれぞれ 3 つの record 分岐を持つ。
- Example: SV non-interference は `rf628_oracle`・`rf628_oracle_rt_alloc`・`test-rt`・`test-full` で代用されない。
- Example: canonical file がない consumer ref では Pass にせず、owner・canonical file・再実行条件・代用禁止を含む `not_run` を記録する。

### Rule: OBS lane は広い lane の成否に依存しない

run step は tuple 確立と fetch 成功、probe output を条件にする。Synvelis では workspace presence も条件に含める。`check`・`test` lane の outcome は条件に入れない。

- Example: contract test は OBS run if 条件に `steps.check.outcome` と `steps.test.outcome` がないことを検査する。

### Rule: evidence optional field は正直に記録する

lane 行は `resolved_ruviform_sha` と `oracle` を記録し、lane-level `expected` / `observed` / `fixture_version` を lane outcome・通常 stdout・rf628 版情報から推測しない。consumer emitter の strict JSONL artifact がある場合だけ、finalize が consumer/case/oracle/run/attempt/tuple identity と schema version を fail-closed 照合して additive `case_results` に保存する。aggregate は `obsCases` に flatten し、`cases` / `caseVerdicts` / overall acceptance へ昇格しない。artifact がない場合は null/未接続のままである。これらは evidence schema v2 / tuple contract v2 の additive extension で表現し、emitter artifact は独立 schemaVersion 1 とする。

- Example: OBS rows の Case spec は `|$RUVIFORM_REV|<oracle>` で終わり、`$FIXTURE_VER` を持たない。
- Example: rf628 rows は従来どおり `|$RUVIFORM_REV|rf628_oracle|$FIXTURE_VER` 系を保持する。

### Rule: candidate-bound row 数は record 分岐から数える

GUI boundary/semantic rows、rf628 oracle file rows、OBS oracle file rows を分けて数える。SV non-interference が 3 分岐化した後、Synvelis の candidate-bound row は GUI 6、rf628 6、OBS 6 の計 18 である。

- Example: contract test は AudioLens 15・Synvelis 18 の candidate-bound row 数を固定する。

### Rule: local green を統合受入と混同しない

local contract test green は実 lane Pass ではない。workflow_dispatch 実走と exact tuple 採取は merge 後の Coordinator gate であり、この slice では `NotRun` と記録する。

## 検証コマンド

- `mise run test-ci-consumer-verify`
- `mise exec -- node --test ci/consumer-verify/`
- `mise exec -- actionlint .github/workflows/consumer-verify.yml`
- `mise exec -- prek run --all-files`
