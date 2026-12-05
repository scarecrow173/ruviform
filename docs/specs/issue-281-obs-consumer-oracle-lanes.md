---
id: "SPEC-281OBS002"
type: "spec"
status: "approved"
title: "Issue #281 OBS consumer oracle lanes — spec"
created: "2026-11-30"
updated: "2026-12-05"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/281"
    - "docs/discovery/issue-281-obs-consumer-oracle-lanes.md"
  implements:
    - "docs/discovery/issue-281-obs-consumer-oracle-lanes.md"
  implemented-by:
    - "docs/designs/issue-281-obs-consumer-oracle-lanes.md"
  depends-on:
    - "POLICIES.md"
  verified-by:
    - "docs/test-specs/issue-281-obs-consumer-oracle-lanes.md"
---

# Issue #281 OBS consumer oracle lanes — spec

## 目的

ruviform の `consumer-verify` workflow に、OBS-06 に対応する headless consumer oracle lane wiring を追加する。本 slice の目的は lane wiring・contract test・doc chain・evidence の整備であり、consumer repo 側 test 本体の修正や exact tuple 実走ではない。

既存 rf628 oracle lane と同じく、canonical file の probe、canonical command の run、実行結果の record を独立した case_id で行う。rf628 lane の成功・失敗・owner を書き換えず、rf628 の結果を OBS oracle の代用にしない。

## canonical lane map

| consumer | case_id slug | oracle field | canonical file | canonical command | owner | 状態 |
| --- | --- | --- | --- | --- | --- | --- |
| audio-lens | `obs-logging-oracle` | `observability` | `crates/al-cli/tests/observability.rs` | `mise run test al-cli --test observability` | `scarecrow173/audio-lens#127` | probe→run→record |
| audio-lens | `obs-noninterference-oracle` | `obs_noninterference` | `crates/al-cli/tests/obs_noninterference.rs` | `mise run test al-cli --test obs_noninterference` | `scarecrow173/audio-lens#127` | probe→run→record |
| synvelis | `obs-logging-oracle` | `logging` | `crates/synvelis-app/tests/logging.rs` | `mise run test synvelis-app --test logging` | `scarecrow173/synvelis#28` | probe→run→record |
| synvelis | `obs-noninterference-oracle` | `obs_noninterference` | `crates/synvelis-app/tests/obs_noninterference.rs` | `mise run test synvelis-app --test obs_noninterference` | `scarecrow173/synvelis#28` | probe→run→record |

case_id は evidence 内で `${CONSUMER_NAME}-<slug>` となる。`obs_noninterference` は canonical test target の論理名であり、ruviform は consumer repo にその test を実装しない。

## 要求

1. canonical file が存在するときだけ canonical command を実行し、file 不在なら owner・再実行条件・代用禁止を含む `not_run` を記録する。
2. probe 未完了なら Fail/NotRun/Skipped の区別を保って probe outcome を記録する。
3. lane step は tuple 確立と fetch 成功を条件にし、`check`・`test` 等の広い lane の成否に依存しない。Synvelis job では workspace presence も条件に含める。
4. requirement は `Required`、level は `OS-L1`、environment_kind は `deterministic-backend` とする。GUI-L2/EXT-L3・physical device・real plugin の証拠として扱わない。
5. `resolved_ruviform_sha` には single-SHA guard 済みの `$RUVIFORM_REV` だけを使う。
6. `expected` / `observed` は記録しない。Synvelis oracle は stdout JSONL で case ごとの expected/observed を emit するが、consumer-verify の per-case ingest は未接続である。workflow は値を捏造・転用せず lane outcome だけを記録する。
7. `fixture_version` は記録しない。Synvelis oracle は `ruviform_audio_test` を利用するが、fixture/case/version 意味論は exact tuple acceptance 側の後続 gate であり、この slice で schema・evaluator・semantic を広げない。rf628 の版情報を無関係な OBS lane へ転用しない。
8. SV PCM/RT/Project non-interference oracle でも、canonical file がない consumer ref を Pass にしない。`rf628_oracle`・`rf628_oracle_rt_alloc`・`test-rt`・`test-full` の成功を代用 Pass にしない。
9. workflow trigger は既存の `workflow_dispatch` 契約を維持し、push/pull_request/schedule を追加しない。
10. local contract test green は実 lane Pass ではない。workflow_dispatch 実走と exact tuple 採取は merge 後の Coordinator gate であり、本 slice では `NotRun` と明記する。

## 非目標

- Synvelis/AudioLens consumer repo の変更、Synvelis oracle 本体の修正、consumer pin 更新。
- per-case machine-readable `expected`/`observed` の ingest、fixture/case/version 照合の実装、evidence schema/evaluator の拡張。
- exact cross-consumer tuple の採取、workflow_dispatch 実走、3OS OS-L1 target-SHA 証拠、consumer-local Full CI 証拠。
- Windows GUI-L2/EXT-L3、physical device、real plugin、実 host acceptance。
- Issue #281 の close 判定や acceptance Pass の付与、owner acceptance gate の完了扱い。
- ruviform crates、manifest/lockfile、mise task、workflow trigger、docs index、lease 外 doc chain の変更。

## 受入条件（本 slice）

- workflow に canonical map どおりの OBS lane が配線され、contract test が probe→run→record・owner・代用禁止・独立性を固定する。
- schema v2 を変更せずに証拠行を表現できる。
- doc chain が日本語で相互参照を持ち、evidence が実行した検証と未実施項目を分離する。
- `mise run test-ci-consumer-verify`、`mise exec -- node --test ci/consumer-verify/`、`mise exec -- actionlint .github/workflows/consumer-verify.yml`、`mise exec -- prek run --all-files` の実行結果が evidence に記録される。
