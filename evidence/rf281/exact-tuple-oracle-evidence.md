---
title: "Issue #281 exact cross-consumer tuple oracle evidence"
issue: 281
status: active
created: 2026-11-29
---

# Issue #281 exact cross-consumer tuple oracle evidence

## 目的と範囲

本書は、rf#281 / OBS-06 の exact cross-consumer tuple について、実際に実行した検証だけを Pass と記録するための証拠台帳である。consumer repo・ruviform crate・依存 pin・manifest/lockfile・mise task・evidence schema・CI workflow は変更していない。workflow/lane wiring の欠陥も発覚しなかったため、`.github/workflows/consumer-verify.yml` と `ci/consumer-verify/` は未変更である。

固定 tuple は次の 3 点である。consumer main の進行に追従せず、ref と expected SHA の両方に同じ SHA を固定した。

| repo | fixed SHA | short |
| --- | --- | --- |
| ruviform | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` | `ef848f5c` |
| audio-lens main | `6b5c2e662c1ec450861fb9109d49ffce2dcf4209` | `6b5c2e6` |
| synvelis main | `20088f32c0e319776e4b3ccb98ec2b6b3be9394c` | `20088f32` |

本証拠は製品受入または rf#281 close 判定ではない。特に、Windows GUI-L2/EXT-L3、consumer repo exact SHA の Full CI、Synvelis PCM/RT/Project non-interference oracle、per-case machine-readable expected/observed emitter は未完了または未接続であり、Pass に転記しない。

## ローカル検証

作業開始 base は `6dff97d7e67239375905de06a7bd6c2d134be411`、最終検証前に取り込んだ `origin/main` は `2cd67b18a44c77ea692f6290d6827bda68aaead4` である。evidence-only branch に commit がなかったため fast-forward で取り込み、merge commit は作っていない。

| command | OS / shell | exit code | result |
| --- | --- | ---: | --- |
| `mise run test-ci-consumer-verify` | Windows 11 Pro 25H2 (26200.7462) / MINGW64 / GNU bash 5.2.37 | 0 | Pass — 98 passed / 0 failed / 0 skipped |

この contract test green は consumer-verify wiring の構文・証拠 schema の検証であり、実 lane Pass ではない。最終検証は最新 main `2cd67b18a44c77ea692f6290d6827bda68aaead4` 取り込み後に再実行し、exit 0 / 98 passed / 0 failed / 0 skipped を確認した。workflow/lane wiring を変更しなかったため追加の actionlint 実施条件は発生しなかった。

## 実行証拠 1: ruviform `consumer-verify.yml` exact tuple run

### Run identity

| field | value |
| --- | --- |
| workflow | `consumer-verify.yml` / `Consumer Verification` |
| run | [`46298936199`](https://github.com/scarecrow173/ruviform/actions/runs/46298936199) |
| event / conclusion | `workflow_dispatch` / `success` |
| dispatch ref | `main` (`headSha` = `2cd67b18a44c77ea692f6290d6827bda68aaead4`) |
| candidate `ruviform_rev` | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |
| consumer access | `anonymous`; both consumer clone/access checks succeeded |
| artifact files | `evidence/rf281/consumer-evidence-audiolens-run-46298936199.json`, `evidence/rf281/consumer-evidence-synvelis-run-46298936199.json` |

dispatch コマンド:

```sh
gh workflow run consumer-verify.yml -R scarecrow173/ruviform --ref main \
  -f ruviform_rev=ef848f5c12a7b31a86c4c8a7196c22a1517a1f11 \
  -f audiolens_ref=6b5c2e662c1ec450861fb9109d49ffce2dcf4209 \
  -f audiolens_expected_sha=6b5c2e662c1ec450861fb9109d49ffce2dcf4209 \
  -f synvelis_ref=20088f32c0e319776e4b3ccb98ec2b6b3be9394c \
  -f synvelis_expected_sha=20088f32c0e319776e4b3ccb98ec2b6b3be9394c
```

`gh run watch 46298936199 -R scarecrow173/ruviform --exit-status` を foreground で実行した。run-level `conclusion=success` は全 required job が完了したことの CI 結果であり、個別 lane の acceptance を意味しない。dispatch ref (`main` の workflow wiring) と検証対象 `ruviform_rev` は別物として記録する。

### Tuple identity

| consumer | expected SHA | resolved SHA | shaMatch | ruviform rev in build logs | verdict |
| --- | --- | --- | --- | --- | --- |
| audio-lens | `6b5c2e662c1ec450861fb9109d49ffce2dcf4209` | `6b5c2e662c1ec450861fb9109d49ffce2dcf4209` | `true` | `rev=ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` | Pass |
| synvelis | `20088f32c0e319776e4b3ccb98ec2b6b3be9394c` | `20088f32c0e319776e4b3ccb98ec2b6b3be9394c` | `true` | `rev=ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` | Pass |

`input`、`expectedSha`、`resolvedSha`、checkout SHA、artifact `tuple` を混同しない。両 artifact で `status=pass` と記録されているが、これは not_run/unsupported を truthfully 記録する consumer-verify schema の lane evidence status であり、rf#281 の受入 Pass ではない。

### OBS oracle lanes（実 outcome）

| consumer / lane | job URL | command observed in log | observed tests | verdict | 注意 |
| --- | --- | --- | --- | --- | --- |
| audio-lens OBS logging oracle | [job 141459414957](https://github.com/scarecrow173/ruviform/actions/runs/46298936199/job/141459414957) | `mise run test al-cli --test observability` | `Running tests/observability.rs`; 13 passed / 0 failed / finished 0.63s | Pass | stdout JSON 保持、logging 既定 OFF、file/stderr sink、format switch 等の case を含む |
| audio-lens OBS non-interference oracle | [job 141459414957](https://github.com/scarecrow173/ruviform/actions/runs/46298936199/job/141459414957) | `mise run test al-cli --test obs_noninterference` | `Running tests/obs_noninterference.rs`; 2 passed / 0 failed / finished 11.82s | Pass | `logging_state_does_not_interfere_with_analysis_cli_or_export` 等 |
| synvelis OBS logging oracle | [job 141459414976](https://github.com/scarecrow173/ruviform/actions/runs/46298936199/job/141459414976) | `mise run test synvelis-app --test logging` | `Running tests/logging.rs`; 11 passed / 0 failed / finished 0.01s | Pass | 既定 disabled/off、CLI/env/default precedence、sink mapping、scoped dispatch 等 |
| synvelis PCM/RT/Project logging/privacy non-interference oracle | — | canonical test file/command 未定義 | canonical target が checkout に存在しない | NotRun | Owner: `scarecrow173/synvelis#28`。`rf628_oracle`・`test-rt`・`test-full` を代用 Pass にしない |

### その他 consumer lanes（実 outcome と扱い）

| consumer | pass lanes（headless/OS-L1 相当） | pass 以外 lane | honest verdict |
| --- | --- | --- | --- |
| audio-lens | `check-full`, `cli-headless`, `test-full`, `rf628-oracle`, `obs-logging-oracle`, `obs-noninterference-oracle`, `gui-boundary`, `gui-semantic` | `gui-consumer-side`: not_run / required / owner `scarecrow173/audio-lens#127`; `gui-real-window`, `macos-os`: unsupported | GUI-L2 は未受入。headless boundary/semantic を GUI-L2 の代用にしない |
| synvelis | `check-full`, `test-full`, `test-rt`, `rf628-oracle`, `rf628-oracle-rt-alloc`, `obs-logging-oracle`, `gui-boundary`, `gui-semantic` | `obs-noninterference-oracle`: not_run / required / owner `scarecrow173/synvelis#28`; `gui-consumer-side`: not_run / required / owner `scarecrow173/synvelis#176` + `scarecrow173/synvelis#177`; `gui-real-window`, `plugin-native-dock`, `macos-os`: unsupported | `test-rt` と rf628 lanes は PCM/RT/Project non-interference oracle の代用 Pass にしない。GUI-L2/native dock は未受入 |

`gui-real-window`、`plugin-native-dock`、`macos-os` の `unsupported` は consumer-verify の Linux headless runner における環境/capability 判定であり、macOS/Windows の製品証拠が存在することを意味しない。

## 実行証拠 2: ruviform `ci.yml` observability 3OS exact SHA run

### SHA dispatch の制約と許可済み temp branch

初回 dispatch は spec どおり対象 SHA を直接 `--ref` に指定した。

```sh
gh workflow run ci.yml -R scarecrow173/ruviform \
  --ref ef848f5c12a7b31a86c4c8a7196c22a1517a1f11 \
  -f expected_sha=ef848f5c12a7b31a86c4c8a7196c22a1517a1f11
```

GitHub REST API は commit SHA を workflow_dispatch ref として受理せず、HTTP 422 / exit 1 で失敗した。この失敗応答は記録し、main や別 ref の run を対象 SHA 証拠に代用していない。Coordinator 許可に基づき、commit/file 変更を加えない dispatch 専用 temp branch `tmp/rf281-ci-evidence-ef848f5c` を exact SHA に作成して使用した。

| operation | command / verification | result |
| --- | --- | --- |
| create | `git push origin ef848f5c12a7b31a86c4c8a7196c22a1517a1f11:refs/heads/tmp/rf281-ci-evidence-ef848f5c` | success; before create remote ref absent |
| dispatch | `gh workflow run ci.yml -R scarecrow173/ruviform --ref tmp/rf281-ci-evidence-ef848f5c -f expected_sha=ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` | accepted; run `46302101064` |
| headSha verification | `gh run view 46302101064 --json headSha` | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |
| delete | `gh api -X DELETE repos/scarecrow173/ruviform/git/refs/heads/tmp/rf281-ci-evidence-ef848f5c` | HTTP 204 / exit 0 |
| deletion verification | remote ls | absent after deletion |

### Run identity

| field | value |
| --- | --- |
| workflow | `ci.yml` / `CI` |
| run | [`46302101064`](https://github.com/scarecrow173/ruviform/actions/runs/46302101064) |
| event / conclusion | `workflow_dispatch` / `success` |
| dispatch ref | `tmp/rf281-ci-evidence-ef848f5c` |
| headSha | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |
| expected SHA | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |
| expected SHA validation | `true` / no mismatch |
| summary artifact | `evidence/rf281/ci-summary-report-run-46302101064.json` |
| summary verdict | `pass` |
| summary jobs | 17 declared jobs / all result `success` / verdict `Pass` |
| checkout SHA artifacts | `evidence/rf281/checkout-sha-observability-verify-ubuntu-latest-run-46302101064.txt`, `evidence/rf281/checkout-sha-observability-verify-windows-latest-run-46302101064.txt`, `evidence/rf281/checkout-sha-observability-verify-macos-run-46302101064.txt` |

`gh run watch 46302101064 -R scarecrow173/ruviform --exit-status` を foreground で実行した。17 jobs が全て success だったが、本 slice で採用する対象は observability-verify 3OS job である。他 lane の success は consumer oracle や GUI/EXT 受入の代用 Pass にしない。

### observability-verify 3OS

| job | job URL | runner image | command / coverage | result | checkout SHA |
| --- | --- | --- | --- | --- | --- |
| observability-verify (ubuntu-latest) | [job 141469794026](https://github.com/scarecrow173/ruviform/actions/runs/46302101064/job/141469794026) | Ubuntu 26.04.1 LTS / image `ubuntu-26.04` version `20261122.9.1` | `mise run test ruviform-observability`; default + `--features otel` + `--features prometheus` + `--features otel,prometheus` | success; aggregated test result lines: 20; `passed=1576`, `failed=0` | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |
| observability-verify (windows-latest) | [job 141469794029](https://github.com/scarecrow173/ruviform/actions/runs/46302101064/job/141469794029) | Windows Server 2025 10.0.26100 Datacenter / image `windows-2025-vs2026` version `20261123.321.1` | same feature matrix | success; aggregated test result lines: 20; `passed=1576`, `failed=0` | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |
| observability-verify-macos | [job 141469794022](https://github.com/scarecrow173/ruviform/actions/runs/46302101064/job/141469794022) | macOS 26.7.2 arm64 / image `macos-26-arm64` version `20261123.0526.1` | same feature matrix | success; aggregated test result lines: 20; `passed=1576`, `failed=0` | `ef848f5c12a7b31a86c4c8a7196c22a1517a1f11` |

この証拠は ruviform `ruviform-observability` crate の OS-L1/native build・test matrix の Pass である。GUI-L2、実 plugin/audio device、physical endpoint、consumer acceptance ではない。

## 実行証拠 3: consumer exact SHA の既存 Full CI 照合

read-only に GitHub API で照合した。

```sh
gh api 'repos/scarecrow173/audio-lens/actions/runs?branch=main&per_page=100' --jq '[.workflow_runs[] | select(.head_sha=="6b5c2e662c1ec450861fb9109d49ffce2dcf4209") | {id,workflow:.name,event,status,conclusion,url:.html_url}]'
gh api 'repos/scarecrow173/synvelis/actions/runs?branch=main&per_page=100' --jq '[.workflow_runs[] | select(.head_sha=="20088f32c0e319776e4b3ccb98ec2b6b3be9394c") | {id,workflow:.name,event,status,conclusion,url:.html_url}]'
```

| consumer | exact SHA existing CI result |
| --- | --- |
| audio-lens `6b5c2e6` | `[]` — exact SHA の既存 Full CI run は見つからない |
| synvelis `20088f32` | `[]` — exact SHA の既存 Full CI run は見つからない |

consumer repo 側 CI の新規 dispatch は本 slice の許可範囲外なので実行していない。したがって exact consumer SHA の consumer-local Full CI 証拠は `NotRun` であり、不足として記録する。ruviform `consumer-verify.yml` run は cross-consumer lane evidence であり、consumer repo CI の代替とみなさない。

## Acceptance mapping（正直な判定）

| AC / gate | verdict | evidence / owner routing |
| --- | --- | --- |
| OBS-01〜11 契約・RT正本・PR `#521` / `#547` 参照確認 | Pass（reference inventory） | 既存 inventory に従い参照確認済み。本 slice で OBS-01〜11 を再実行した意味ではない |
| ruviform observability 3OS native build/link・feature matrix・headless contract | Pass（OS-L1 限定） | run `46302101064` / SHA exact / 3OS success / each 1576 passed・0 failed |
| exact tuple identity and consumer clone/access | Pass | run `46298936199`; expected=resolved, `shaMatch=true`, ruviform pin exact |
| AL logging/privacy/CLI/stdout/f64 pipeline non-interference headless oracle | Pass（headless） | observability 13/13 pass; obs_noninterference 2/2 pass。GUI-L2 acceptance ではない |
| SV app logging oracle | Pass（headless） | logging 11/11 pass |
| SV PCM/RT/Project logging/privacy non-interference oracle | NotRun | canonical test file/command 未定義。owner `scarecrow173/synvelis#28`。`test-rt` / rf628 pass は代用しない |
| consumer exact SHA 側 Full CI evidence | NotRun | audio-lens/synvelis exact SHA とも既存 run `[]`; consumer repo dispatch は scope 外 |
| Windows GUI-L2 consumer-side GUI integration | NotRun / Unsupported（環境） | AL `gui-consumer-side` not_run owner `scarecrow173/audio-lens#127`; SV `gui-consumer-side` not_run owner `scarecrow173/synvelis#176` + `scarecrow173/synvelis#177`; `gui-real-window` unsupported on consumer-verify Linux runner。headless semantic/boundary pass は代用しない |
| Windows EXT-L3 real plugin host/audio endpoint/native dock | NotRun / Unsupported（環境） | SV `plugin-native-dock` unsupported; owners `scarecrow173/synvelis#176`, ruviform real-window/GUI runner `#631`、virtual endpoint `#629`、canonical ABI test plugin `#630` の依存を解消するまで未受入 |
| macOS consumer OS lanes | Unsupported in this evidence | consumer-verify artifact の `macos-os` unsupported; exact consumer SHA Full CI も NotRun。Pass 転記しない |
| per-case machine-readable expected/observed and versioned OBS fixture | NotRun / not recorded | consumer tests emitter 未接続、OBS canonical versioned fixture の確認なし。値を捏造しない。rf#628 fixture fields は存在しても OBS fixture_version に転用しない |
| rf`#219` / rf`#294` owner-routing input | Recorded; issue handoff NotRun | 両 issue は CLOSED のため再開・編集・コメントしない。structured artifacts と本 ledger が routing input |

したがって本 slice の conclusion は「exact tuple に対する headless cross-consumer oracle と ruviform observability 3OS OS-L1 証拠は採取できたが、GUI-L2/EXT-L3・consumer-local Full CI・SV non-interference oracle は未受入/不足であり、rf#281 を acceptance Pass とはしない」である。

## Artifact index

| file | role |
| --- | --- |
| `evidence/rf281/consumer-evidence-audiolens-run-46298936199.json` | audio-lens exact tuple consumer evidence artifact |
| `evidence/rf281/consumer-evidence-synvelis-run-46298936199.json` | synvelis exact tuple consumer evidence artifact |
| `evidence/rf281/ci-summary-report-run-46302101064.json` | ruviform exact SHA Full CI summary artifact |
| `evidence/rf281/checkout-sha-observability-verify-ubuntu-latest-run-46302101064.txt` | ubuntu observability job checkout SHA artifact |
| `evidence/rf281/checkout-sha-observability-verify-windows-latest-run-46302101064.txt` | windows observability job checkout SHA artifact |
| `evidence/rf281/checkout-sha-observability-verify-macos-run-46302101064.txt` | macos observability job checkout SHA artifact |
| `evidence/rf281/exact-tuple-oracle-evidence.json` | machine-readable rollup of this ledger |

## Notes / non-goals

- consumer repo、ruviform crates、依存 pin、manifest、lockfile、mise task、evidence schema は変更していない。
- workflow/lane wiring の「改善」は行っていない。欠陥が発覚しなかったため lease 内修正も行っていない。
- rf#219/rf#294 は CLOSED のまま維持し、コメントや bookkeeping を行っていない。
- docs index (`docs/**/README.md`) は Coordinator-owned のため編集していない。
