---
title: "Issue #281 exact tuple 8ed7cd7d oracle evidence"
issue: 281
status: active
created: 2026-12-06
---

# Issue #281 exact tuple 8ed7cd7d oracle evidence

## 目的と範囲

本書は、rf#281 / OBS-06 の fixed tuple `8ed7cd7d` に対して取得済みだった GitHub Actions evidence を、実 run と artifact に追跡できる形で永続化した台帳である。本 slice は evidence-only であり、consumer repo、ruviform crate、workflow、evidence schema、mise task、manifest/lockfile、docs index は変更していない。workflow_dispatch、consumer repo CI の dispatch、workflow rerun、artifact 再生成も行っていない。

固定 tuple は次の 3 点である。consumer main の進行に追従せず、ref と expected SHA の両方を同じ SHA に固定した run を対象にする。

| repo | fixed SHA | short |
| --- | --- | --- |
| ruviform | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | `8ed7cd7d` |
| audio-lens | `7e1203765bd9b2f89760f824176c960dc010795d` | `7e120376` |
| synvelis | `64116fc51fb1c9dd386b20c26db961ab2792b5ab` | `64116fc5` |

記録時点の ruviform `origin/main` は `437aaa8ab81a23c92915573dcd56c50fbb817899` である。evidence 対象の `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` はその ancestor であり、`git rev-list --count 8ed7cd7d..origin/main` は 10 だった。両者は異なる revision なので、current main や別 SHA の CI/evidence を `8ed7cd7d` tuple の証拠へ読み替えない。逆に、この tuple の Pass を current main や rf#281 全体の acceptance Pass へ転用しない。

旧 ledger `evidence/rf281/exact-tuple-oracle-evidence.md` / `.json` は `ef848f5c` tuple の履歴として保持し、本 slice では上書き、修正、移動をしていない。旧 ledger の「Synvelis OBS non-interference NotRun」は、run `46298936199` と `ef848f5c` tuple に対する記録である。本 ledger の Pass は、PR #1195 の merge commit `46d2d1a646c73548bc8d131032f49d00cabd91b7` を workflow wiring source とする run `47486605668` と `8ed7cd7d` tuple に対する新しい記録であり、旧記録を遡って書き換えるものではない。

## 作業 base と検証入口

作業開始 base は `437aaa8ab81a23c92915573dcd56c50fbb817899`、branch は `chore/281-exact-tuple-8ed7cd7d-evidence` である。開始時に `git fetch origin --prune` を実行し、`origin/main` が同じ SHA であることを確認した。最終検証前の取り込み確認でも `origin/main` は変わっていない。ledger 本文へ自分自身の最終 commit SHA を自己参照として埋め込むことはできないため、commit SHA は PR と worker report に記録する。ここには base SHA と `origin/main` の関係を記録する。

| kind | command | OS / shell | exit code | result |
| --- | --- | --- | ---: | --- |
| canonical | `mise run test-ci-consumer-verify` | Windows-11-10.0.26300-SP0 / MINGW64 / GNU bash 5.3.9 / node v26.12.1 | 0 | Pass — tests 98 / pass 98 / fail 0 / cancelled 0 / skipped 0 |

この contract test green は consumer-verify evaluator と workflow wiring の schema/status 語彙回帰確認である。実 lane Pass、製品受入、rf#281 acceptance Pass ではない。出力中の `error:` 行は、不正入力を拒否できることを確認する negative test の期待出力である。

補助確認（canonical ではない衛生確認）の結果は次のとおりである。OS / shell は canonical と同じである。

| kind | command | exit code | result |
| --- | --- | ---: | --- |
| 補助: JSON parse | `node -e "JSON.parse(...)"` を `evidence/rf281/*.json` 8 件（新旧両 ledger を含む）へ実行 | 0 | 8 件すべて parse 成功 |
| 補助: 空白エラー検査 | `git diff --check -- evidence/rf281`（intent-to-add 後） | 0 | whitespace error なし |
| 補助: artifact SHA-256 再照合 | `sha256sum` を保存済み 6 ファイルへ再実行 | 0 | 6 件すべて初回記録値と一致 |
| 補助: rollup 整合性照合 | rollup JSON と 3 artifact の stable field（coverage、shaMatch、resolvedSha、status、headSha、verdict、jobs、checkoutShas、non-pass lane 件数）を node script で比較 | 0 | すべて一致 |

これらは Markdown/JSON 衛生と evidence 整合性の補助確認であり、canonical 検証や lane 受入ではない。

## 証拠取得方法と整合性照合

取得は read-only の `gh run view`、`gh api`、`gh run download` で行った。主なコマンドは次のとおりである。

```sh
gh run view 47486605668 --repo scarecrow173/ruviform --json databaseId,url,workflowName,event,conclusion,status,headSha,headBranch,createdAt,updatedAt,displayTitle
gh run view 47470270457 --repo scarecrow173/ruviform --json databaseId,url,workflowName,event,conclusion,status,headSha,headBranch,createdAt,updatedAt,displayTitle
gh api repos/scarecrow173/ruviform/actions/runs/47486605668/artifacts
gh api repos/scarecrow173/ruviform/actions/runs/47470270457/artifacts
gh run download 47486605668 --repo scarecrow173/ruviform -n consumer-evidence-audiolens-attempt-1 -n consumer-evidence-synvelis-attempt-1
gh run download 47470270457 --repo scarecrow173/ruviform -n ci-summary-report-attempt-1 -n checkout-sha-observability-verify-ubuntu-latest-attempt-1 -n checkout-sha-observability-verify-windows-latest-attempt-1 -n checkout-sha-observability-verify-macos-attempt-1
```

artifact 内の元ファイル名と保存先の対応、artifact identity、保存ファイルの SHA-256 は次のとおりである。zip container 自体は `gh run download` の展開後に残していない。照合対象は artifact の内容ファイルであり、zip container のバイト列ではない。

| artifact id / name | artifact 内ファイル | 保存先 | SHA-256 |
| --- | --- | --- | --- |
| `15919061459` / `consumer-evidence-audiolens-attempt-1` | `consumer-evidence-audiolens.json` | `evidence/rf281/consumer-evidence-audiolens-run-47486605668.json` | `3b614681ab26a036633f9d6c8520bcd8f91c6ed70e5118a34da9a3f294b84c90` |
| `15919555420` / `consumer-evidence-synvelis-attempt-1` | `consumer-evidence-synvelis.json` | `evidence/rf281/consumer-evidence-synvelis-run-47486605668.json` | `93d545dd6d0a4a3c6369cecd1e07c6a3185fa8905ef36c259f1e85260ed9d799` |
| `15911811543` / `ci-summary-report-attempt-1` | `ci-summary-report.json` | `evidence/rf281/ci-summary-report-run-47470270457.json` | `932f73faa1340691cbec1e7bca59e3542a7c61fa9ffd3aa8c9bd2c1672cc2672` |
| `15910998283` / `checkout-sha-observability-verify-ubuntu-latest-attempt-1` | `checkout-sha-observability-verify-ubuntu-latest-attempt-1.txt` | `evidence/rf281/checkout-sha-observability-verify-ubuntu-latest-run-47470270457.txt` | `653eea1efa0f180cdb33a1f05bde9073072224507f5b7bf461f517d0f048331f` |
| `15911540814` / `checkout-sha-observability-verify-windows-latest-attempt-1` | `checkout-sha-observability-verify-windows-latest-attempt-1.txt` | `evidence/rf281/checkout-sha-observability-verify-windows-latest-run-47470270457.txt` | `653eea1efa0f180cdb33a1f05bde9073072224507f5b7bf461f517d0f048331f` |
| `15912060226` / `checkout-sha-observability-verify-macos-attempt-1` | `checkout-sha-observability-verify-macos-attempt-1.txt` | `evidence/rf281/checkout-sha-observability-verify-macos-run-47470270457.txt` | `653eea1efa0f180cdb33a1f05bde9073072224507f5b7bf461f517d0f048331f` |

保存直後に各ファイルの SHA-256 を計算し、2026-12-06T01:20:04Z 前後の再照合では次の 3 種を確認した。

1. 保存ファイルの SHA-256 を再計算し、初回計算値と一致することを確認した。
2. 同じ artifact を再 download して展開した内容ファイルと、保存ファイルの SHA-256 が 6 件すべて一致した。あわせて、consumer evidence では schema/contract/run/candidate/consumer/tuple/status/coverage/lanes、ci summary では schema/event/headSha/expectedSha/commonSha/workflow/runUrl/verdict/jobs/checkoutShas の stable field 一致を確認した。
3. GitHub 側 live metadata を read-only に再照合し、run `47486605668` が conclusion `success` / headSha `46d2d1a646c73548bc8d131032f49d00cabd91b7`、run `47470270457` が conclusion `success` / headSha `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` のままであることを確認した。

## 実行証拠 1: ruviform `consumer-verify` exact tuple run

### Run identity と dispatch inputs

| field | value |
| --- | --- |
| workflow | `consumer-verify` |
| run | [`47486605668`](https://github.com/scarecrow173/ruviform/actions/runs/47486605668) |
| event / status / conclusion | `workflow_dispatch` / `completed` / `success` |
| headBranch / headSha | `main` / `46d2d1a646c73548bc8d131032f49d00cabd91b7` |
| workflow wiring source | PR [`#1195`](https://github.com/scarecrow173/ruviform/pull/1195) merge commit `46d2d1a646c73548bc8d131032f49d00cabd91b7` |
| candidate `ruviform_rev` | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` |
| access mode | `anonymous` |
| artifact files | `evidence/rf281/consumer-evidence-audiolens-run-47486605668.json`, `evidence/rf281/consumer-evidence-synvelis-run-47486605668.json` |

preflight log の env では dispatch inputs が `RUVIFORM_REV=8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、`IN_AUDIOLENS_REF=7e1203765bd9b2f89760f824176c960dc010795d`、`IN_AUDIOLENS_EXPECTED=7e1203765bd9b2f89760f824176c960dc010795d`、`IN_SYNVELIS_REF=64116fc51fb1c9dd386b20c26db961ab2792b5ab`、`IN_SYNVELIS_EXPECTED=64116fc51fb1c9dd386b20c26db961ab2792b5ab`、両 consumer の extra tasks は空だった。run の `headSha` は workflow wiring source であり、検証対象の candidate `ruviform_rev` ではない。両者を混同しない。

| job | job id | conclusion | role |
| --- | ---: | --- | --- |
| preflight | [145569626588](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569626588) | success | input validation / evaluator self-test / access probe |
| verify-audiolens | [145569772362](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772362) | success | AudioLens exact tuple lanes and artifact upload |
| verify-synvelis | [145569772384](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772384) | success | Synvelis exact tuple lanes and artifact upload |
| summary | [145572782227](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145572782227) | success | evidence aggregation / not-run-is-not-pass enforcement |

### Tuple identity

| consumer | expected SHA | resolved SHA | shaMatch | ruviform rev | artifact status |
| --- | --- | --- | --- | --- | --- |
| audio-lens | `7e1203765bd9b2f89760f824176c960dc010795d` | `7e1203765bd9b2f89760f824176c960dc010795d` | `true` | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | `pass` |
| synvelis | `64116fc51fb1c9dd386b20c26db961ab2792b5ab` | `64116fc51fb1c9dd386b20c26db961ab2792b5ab` | `true` | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | `pass` |

両 artifact の `tuple.ruviformRev` も fixed tuple と一致する。compile log でも ruviform dependency は `rev=8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677#8ed7cd7d` と表示された。artifact `status=pass` は、tuple mismatch と lane fail がなく、少なくとも 1 つの lane が pass だったことを示す fail-closed schema の status である。`not_run`、`unsupported`、`skipped` は coverage に残り、Pass に変換されない。したがって、この status は lane evidence の存在を示すだけで、rf#281 acceptance Pass ではない。

### OBS oracle lanes

| consumer / lane | job URL | canonical command in artifact | observed result | verdict | 注意 |
| --- | --- | --- | --- | --- | --- |
| AudioLens OBS logging oracle | [job 145569772362](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772362) | `mise run test al-cli --test observability` | 13 passed / 0 failed / finished in 0.07s | Pass | stdout JSON 保持、logging 既定 OFF、file/stderr sink、format switch、file sink failure、malformed option を含む |
| AudioLens OBS non-interference oracle | [job 145569772362](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772362) | `mise run test al-cli --test obs_noninterference` | 2 passed / 0 failed / finished in 13.88s | Pass | f64 analysis value、JSON CLI output、export artifact、sentinel privacy の headless oracle |
| Synvelis OBS logging oracle | [job 145569772384](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772384) | `mise run test synvelis-app --test logging` | 11 passed / 0 failed / finished in 0.00s | Pass | 既定 disabled/off、CLI/env/default precedence、sink mapping、scoped dispatch、degraded best-effort sink を含む |
| Synvelis OBS non-interference oracle | [job 145569772384](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772384) | `mise run test synvelis-app --test obs_noninterference` | 1 passed / 0 failed / finished in 0.06s | Pass | deterministic scripted backend の record→commit→save→reload、RT allocation/drop、sentinel privacy の headless oracle |

Synvelis OBS non-interference oracle は、PR #1195 で canonical wiring へ接続された後の run `47486605668` で Pass になった。artifact の case id は `synvelis-obs-noninterference-oracle`、oracle は `obs_noninterference`、target SHA tuple は ruviform `8ed7cd7d` / synvelis `64116fc5` である。この新事实は旧 `ef848f5c` ledger の NotRun 記述を訂正するのではなく、tuple と run が異なることを示す。

### Consumer lane coverage

| consumer | pass | fail | notRun | unsupported | skipped | artifact status |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| audio-lens | 18 | 0 | 1 | 2 | 1 | `pass` |
| synvelis | 20 | 0 | 1 | 3 | 1 | `pass` |

pass 以外の lane は artifact の実値どおりである。

| consumer / case | level / requirement | outcome | reason / owner |
| --- | --- | --- | --- |
| `audiolens-extra-aggregate` | OS-L1 / Required | `skipped` | dispatch input の extra tasks が空のため集計対象なし。Pass ではない |
| `audiolens-gui-consumer-side` | OS-L1 / Required | `not_run` | AL `#127` owner。consumer 通常 View/Domain headless fixture 未実装 |
| `audiolens-gui-real-window` | GUI-L2 / Required | `unsupported` | RF `#631` + AL `#127`。ubuntu headless runner では capability 不足 |
| `audiolens-macos-os` | OS-L1 / Required | `unsupported` | 対象 revision の macOS 実測が別途必要。本 run は ubuntu のみ |
| `synvelis-extra-aggregate` | OS-L1 / Required | `skipped` | dispatch input の extra tasks が空のため集計対象なし。Pass ではない |
| `synvelis-gui-consumer-side` | OS-L1 / Required | `not_run` | SV `#176` / `#177` owner。consumer 通常 View/Domain headless fixture 未実装 |
| `synvelis-gui-real-window` | GUI-L2 / Required | `unsupported` | RF `#631` + SV `#176` / `#177`。ubuntu headless runner では capability 不足 |
| `synvelis-plugin-native-dock` | EXT-L3 / Required | `unsupported` | RF `#388` / `#389` + RF `#630` + SV `#176`。Floating/Generic fallback のみの成功は採用 Pass にしない |
| `synvelis-macos-os` | OS-L1 / Required | `unsupported` | 対象 revision の macOS 実測が別途必要。本 run は ubuntu のみ |

`gui-boundary` と `gui-semantic` は両 consumer とも pass だが、headless boundary/semantic contract であり、実 GUI、Native Dock、Audio Device、Plugin Host、Windows L2/L3 受入の代用ではない。`unsupported` は consumer-verify の ubuntu headless runner における capability 判定であり、対象 OS や実機環境の製品証拠が存在することを意味しない。

## 実行証拠 2: ruviform `ci` observability 3OS exact SHA run

### Run identity

| field | value |
| --- | --- |
| workflow | `ci` |
| run | [`47470270457`](https://github.com/scarecrow173/ruviform/actions/runs/47470270457) |
| event / status / conclusion | `workflow_dispatch` / `completed` / `success` |
| headBranch / headSha | `main` / `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` |
| expected / common / event SHA | すべて `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` |
| summary artifact | `evidence/rf281/ci-summary-report-run-47470270457.json` |
| summary verdict | `pass` |
| summary jobs | 17 declared jobs / all result `success` / verdict `Pass` |
| checkout SHA entries | 22 entries / all `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` / mismatch なし |

### observability-verify 3OS

| job | job URL | result | checkout SHA | aggregated tests |
| --- | --- | --- | --- | --- |
| observability-verify (ubuntu-latest) | [job 145516890650](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890650) | success | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | 20 result lines / 1576 passed / 0 failed |
| observability-verify (windows-latest) | [job 145516890425](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890425) | success | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | 20 result lines / 1576 passed / 0 failed |
| observability-verify-macos | [job 145516890405](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890405) | success | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | 20 result lines / 1576 passed / 0 failed |

3 件とも job steps で `mise run check-observability`、`mise run test-observability`、`mise run lint-observability` が success だった。この証拠は ruviform observability の OS-L1/native build/headless feature matrix の Pass である。GUI-L2/EXT-L3、実 Audio Device、実 Plugin、consumer acceptance の代用ではない。

## 実行証拠 3: consumer exact SHA の既存 CI 照合

consumer repo CI は再実行せず、GitHub API と既存 log を read-only に照合した。照合コマンドは次のとおりである。

```sh
gh api 'repos/scarecrow173/audio-lens/actions/runs?head_sha=7e1203765bd9b2f89760f824176c960dc010795d&per_page=100'
gh api 'repos/scarecrow173/synvelis/actions/runs?head_sha=64116fc51fb1c9dd386b20c26db961ab2792b5ab&per_page=100'
gh run view 47486602813 --repo scarecrow173/synvelis --json databaseId,url,workflowName,event,conclusion,status,headSha,headBranch
gh run view --repo scarecrow173/synvelis --job 145582068916 --log
```

| consumer | exact SHA existing CI result | verdict |
| --- | --- | --- |
| audio-lens `7e120376` | run [`47497113333`](https://github.com/scarecrow173/audio-lens/actions/runs/47497113333) / `ci-issue-tracker-reconcile` / schedule / success のみ。consumer-local Full CI は見つからない | NotRun |
| synvelis `64116fc5` | run [`47486602813`](https://github.com/scarecrow173/synvelis/actions/runs/47486602813) / `ci` / workflow_dispatch / headSha exact / success。14 jobs はすべて success で、ci-summary log は `CI_SUMMARY_MODE=full`、head/expected/resolved `64116fc5`、ruviform `8ed7cd7d` を示し、`all required lanes passed; evidence recorded` を出力した | Pass（consumer-local CI の範囲） |

AudioLens では consumer-local Full CI が見つからないため、consumer-verify run をその代用にしない。Synvelis の Pass も exact SHA `64116fc5` に対する consumer-local CI の証拠であり、Windows GUI-L2/EXT-L3 や rf#281 全体の受入を意味しない。

## Acceptance mapping（正直な判定）

| AC / gate | requirement | verdict | evidence / reason |
| --- | --- | --- | --- |
| OBS-01〜11 契約・RT正本・PR `#521` / `#547` 参照確認 | Required | Pass（reference inventory） | Issue 側は checked 済み。既存 inventory と旧 ledgerで参照確認済み。本 slice で OBS-01〜11 を再実行した意味ではない |
| fixed tuple identity / consumer clone/access / exact ruviform pin | Required | Pass | run `47486605668`。expected=resolved、`shaMatch=true`、artifact tuple と build log rev が一致 |
| ruviform observability 3OS native build/link・feature matrix・headless contract | Required | Pass（OS-L1 限定） | run `47470270457`。ubuntu/windows/macOS success、checkout SHA exact、各 1576 passed / 0 failed |
| AudioLens logging/privacy/CLI stdout/f64 non-interference headless oracle | Required | Pass（headless 限定） | observability 13/13 pass、obs_noninterference 2/2 pass。GUI-L2/EXT-L3 ではない |
| Synvelis logging oracle | Required | Pass（headless 限定） | logging 11/11 pass。GUI-L2/EXT-L3 ではない |
| Synvelis PCM/RT/Project logging/privacy non-interference oracle | Required | Pass（headless 限定） | obs_noninterference 1/1 pass。deterministic scripted backend、VirtualClock/PCM/Fault を使う headless oracle。実 OS endpoint や実 plugin の証拠ではない |
| Headless oracle と failure/degradation の分離 | Required | NotRun | AL/SV の logging tests 内では file sink failure、malformed option、degraded best-effort sink の case が pass しているが、artifact 上は独立した failure oracle lane として分離されていない。pass を独立 failure 検証へ転記しない |
| Virtual-first の owner/受入整合（RF `#628`〜`#631` を使う cross-consumer 検証） | Required | NotRun（最終受入） | headless oracle は RF `#628` 系 fixture/backend を使用して pass。しかし Windows GUI-L2/EXT-L3、実 window、virtual OS endpoint、canonical ABI plugin、Native Dock の受入証拠は不足。RF `#629`〜`#631` の存在を製品受入 Pass と同視しない |
| 仮想優先 gate：AL f64/長尺/CLI/Privacy と SV PCM/RT/Project/Plugin/GUI の独立結果を fixture SHA/Case/version と環境ごとに照合して `#294` へ引き渡す | Required | NotRun | 独立 headless oracle は pass。ただし OBS lanes の `fixture_version` は null、per-case expected/observed は null、`#294` は CLOSED で formal handoff 未解決。Plugin/GUI も未受入 |
| consumer exact SHA 側 Full CI evidence — Synvelis | Required | Pass（consumer-local CI の範囲） | synvelis run `47486602813` / exact SHA / full mode all required lanes passed |
| consumer exact SHA 側 Full CI evidence — AudioLens | Required | NotRun | exact SHA では `ci-issue-tracker-reconcile` のみ。Full CI run 不在。consumer-verify run は代用しない |
| Windows GUI-L2 consumer-side GUI integration | Required | NotRun / Unsupported | AL/SV `gui-consumer-side` は Required `not_run`。`gui-real-window` は Required `unsupported` on ubuntu headless。headless semantic/boundary pass は代用しない |
| Windows EXT-L3 real plugin host/audio endpoint/native dock | Required | NotRun / Unsupported | `plugin-native-dock` は Required `unsupported`。Audio Device、実 plugin ABI、Native Dock、仮想 OS endpoint 経路の consumer 別受入証拠は未取得 |
| macOS/Linux GUI-L2/EXT-L3 | Deferred | NotRun | 現行ポリシーでは利用要件発生まで Deferred。今回の unsupported/not_run を Pass にしない |
| macOS consumer OS-L1 lane | Required | NotRun / Unsupported | artifact の `macos-os` は ubuntu runner で unsupported。Synvelis exact CI には macOS verify 系 success があるが、AudioLens exact Full CI は NotRun。mixed evidence を両 consumer の Pass にまとめない |
| per-case machine-readable expected/observed ingest | Required | NotRun | OBS lanes の `expected` / `observed` / `fixture_version` は null または未接続。値を捏造しない |
| rf`#219` / rf`#294` formal handoff | Required | NotRun | 両 issue は CLOSED。本 slice は reopen/edit/comment しない。structured artifact と ledger は routing input であり、正式 handoff の完了ではない |
| rf#281 acceptance | Required | NotRun | headless/OS-L1 証拠は揃ったが、Windows GUI-L2/EXT-L3、AudioLens exact Full CI、formal handoff、per-case ingest が残る。overall status `pass` や CI green を acceptance Pass に転用しない |

## Artifact index

| file | role |
| --- | --- |
| `evidence/rf281/consumer-evidence-audiolens-run-47486605668.json` | AudioLens exact tuple consumer evidence artifact |
| `evidence/rf281/consumer-evidence-synvelis-run-47486605668.json` | Synvelis exact tuple consumer evidence artifact |
| `evidence/rf281/ci-summary-report-run-47470270457.json` | ruviform exact SHA CI summary artifact |
| `evidence/rf281/checkout-sha-observability-verify-ubuntu-latest-run-47470270457.txt` | ubuntu observability job checkout SHA artifact |
| `evidence/rf281/checkout-sha-observability-verify-windows-latest-run-47470270457.txt` | windows observability job checkout SHA artifact |
| `evidence/rf281/checkout-sha-observability-verify-macos-run-47470270457.txt` | macos observability job checkout SHA artifact |
| `evidence/rf281/exact-tuple-8ed7cd7d-oracle-evidence.json` | machine-readable rollup of this ledger |

## 残件と非目標

- Windows GUI-L2/EXT-L3 の実 Window、本番 OS 仮想 Endpoint、実 ABI Test Plugin、Audio Device、Native Dock に対する consumer 別受入証拠は未取得である。
- AudioLens exact SHA `7e120376` の consumer-local Full CI は NotRun である。
- rf`#219` / rf`#294` は CLOSED のままである。formal handoff の解釈確定、後続 owner routing、issue 再開/編集/comment は本 slice の対象外である。
- per-case machine-readable expected/observed emitter の実装と ingest 接続は本 slice の対象外である。
- `8ed7cd7d` tuple は current main `437aaa8a` と異なる。exact-SHA でない CI/evidence を対象 SHA の Pass と読み替えず、この tuple の Pass を current main や rf#281 全体の acceptance Pass に転用しない。
- docs index (`docs/**/README.md`) は Coordinator-owned のため編集していない。workflow、schema、crate、consumer repo も変更していない。
