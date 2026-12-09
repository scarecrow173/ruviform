# OBS-06 case-level ledger — fixed tuple `8ed7cd7d`

- 記録日: 2026-12-09
- 対象 Issue: [ruviform #281](https://github.com/scarecrow173/ruviform/issues/281)
- 性質: evidence 照合 ledger。新しい cross-consumer 実測、workflow dispatch、consumer repo の変更、issue 編集は行っていない。同一 run の既存 artifact から機械可読 aggregate を派生したが、outcome/verdict は再解釈していない。
- 語彙: 要求状態 `Required` / `Deferred` / `NotApplicable`、証拠 outcome `pass` / `fail` / `not_run` / `unsupported` / `skipped`、判定 verdict `Pass` / `Fail` / `NotRun` / `Unsupported`。`success` や `status=pass` を個別 Case の `Pass` へ転用しない。
- successor routing: RF #294/#219 は CLOSED の歴史的 owner である。本 ledger 内の `#294` は過去の handoff 文脈を示し、現行 owner ではない。現行の candidate tuple owner は `.github/workflows/consumer-verify.yml`、scheduling owner は `.github/workflows/daily-ci.yml` の `decide-consumer-verify`、aggregate owner は `ci/consumer-verify/evidence.mjs aggregate` である。

## 1. Fixed tuple と照合境界

| repo | fixed SHA | current main（2026-12-09 照合） | 差分 |
| --- | --- | --- | --- |
| ruviform | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` | `627b2929406210d21d3c0100b5377cf939f08130` | fixed SHA は ancestor。`git rev-list --count` は 38 |
| audio-lens | `7e1203765bd9b2f89760f824176c960dc010795d` | `0dd5d1b4b8e480d790c099fbb7c3345c8ee93d8d` | GitHub compare は `ahead` / ahead 16 / behind 0 |
| synvelis | `64116fc51fb1c9dd386b20c26db961ab2792b5ab` | `ec6aca347475669b50b49dbf35e3b31af9c33a19` | GitHub compare は `ahead` / ahead 87 / behind 0 |

`crates/ruviform-observability`、`crates/ruviform-rt`、`crates/ruviform-audio-test` は `8ed7cd7d..627b2929` で diff ゼロだった。ただし repository 全体と両 consumer main は進んでおり、consumer-verify workflow も fixed tuple 後の `46d2d1a6` を wiring source として使っている。したがって `8ed7cd7d` tuple の証拠は fixed tuple にだけ帰属し、current main 受入には使わない。current main を OBS-06 の candidate にするには re-pin が必要である。理由は、対象コード diff がなくても candidate tuple の repo/SHA 同一性、consumer resolved SHA、CI run、artifact が fixed tuple に固定されているためであり、本 slice では re-pin しない。

## 2. 証拠源の分離

| evidence source | repo / SHA | OS scope | run / artifact | この ledger での使い方 |
| --- | --- | --- | --- | --- |
| ruviform exact CI | ruviform `8ed7cd7d` | ubuntu / windows / macOS | [run 47470270457](https://github.com/scarecrow173/ruviform/actions/runs/47470270457), `ci-summary-report-run-47470270457.json` | Ruviform 共通契約 OS-L1 |
| consumer-verify exact tuple | ruviform candidate `8ed7cd7d` + AL `7e120376` / SV `64116fc5` | ubuntu-latest headless | [run 47486605668](https://github.com/scarecrow173/ruviform/actions/runs/47486605668), `consumer-evidence-audiolens-run-47486605668.json`, `consumer-evidence-synvelis-run-47486605668.json`, derived `consumer-evidence-cross-consumer-aggregate-run-47486605668.json` | AudioLens / Synvelis の headless consumer oracle、lane outcome、consumer 別 verdict 集約 |
| AudioLens exact repo CI search | audio-lens `7e120376` | — | [run 47497113333](https://github.com/scarecrow173/audio-lens/actions/runs/47497113333)（`ci-issue-tracker-reconcile` のみ） | consumer-local Full CI は `NotRun` |
| Synvelis exact repo CI | synvelis `64116fc5` | ubuntu / windows / macOS | [run 47486602813](https://github.com/scarecrow173/synvelis/actions/runs/47486602813) | Synvelis consumer-local CI |
| current ruviform CI context | ruviform `627b2929` | ubuntu / windows / macOS | [run 48007921414](https://github.com/scarecrow173/ruviform/actions/runs/48007921414), `ci-summary-report-run-48007921414.json` | current main の参考証拠。fixed tuple の証拠へ混ぜない |

current context artifact の保存値は次のとおりである。`ci-summary-report-run-48007921414.json` SHA-256 `1d2b3fe7aacdc9e00bc0264733fbb83cf844aa0b5fe86514e43868a728d8e4bb`、3 件の observability checkout SHA file はいずれも SHA-256 `f40b557a56ce7f959b4801ad44b610f929c8e6d71dc6f453e75d920d537b8d57` で内容は `627b2929406210d21d3c0100b5377cf939f08130`。これらは current main run の artifact であり、fixed tuple の case verdict には使わない。

## 3. Ruviform 共通契約（fixed tuple）

| case | repo / SHA | OS / feature | level / requirement | expected | observed | verdict | run URL / evidence | Owner routing |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `rf-obs-feature-matrix-ubuntu` | ruviform `8ed7cd7d` | ubuntu-latest。default / `logging` / `tracing-export` / `allocation-probe` / `integration` / all features | OS-L1 / Required | `mise run check-observability`、`test-observability`、`lint-observability` が成功 | job success。20 result lines、1576 passed / 0 failed | Pass | [job 145516890650](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890650), checkout artifact | RF #281 gate。CI 維持は RF #598。契約不良は該当 OBS component owner |
| `rf-obs-feature-matrix-windows` | ruviform `8ed7cd7d` | windows-latest。同上 | OS-L1 / Required | 同上 | job success。20 result lines、1576 passed / 0 failed | Pass | [job 145516890425](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890425), checkout artifact | 同上 |
| `rf-obs-feature-matrix-macos` | ruviform `8ed7cd7d` | macos-latest。同上 | OS-L1 / Required | 同上 | job success。20 result lines、1576 passed / 0 failed | Pass | [job 145516890405](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890405), checkout artifact | 同上 |
| `rf-obs-rt-contract-linux` | ruviform `8ed7cd7d` | ubuntu-latest。RT no-alloc / record / timing 関連 | OS-L1 / Required | `mise run test-rt` が RT 契約を fail なく実行 | `rt-verify` job success。job-level evidence。個別 test 名の artifact 永続化はない | Pass（job-level OS-L1） | [job 145516890269](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890269), `ci-summary-report-run-47470270457.json` | RF #281 gate。RT 契約不良は OBS-02/05/08 component owner |
| `rf-obs-msrv-all-features-linux` | ruviform `8ed7cd7d` | ubuntu-latest。rust 1.89 all features | OS-L1 / Required | `msrv-verify` job success | job success。ci-summary verdict Pass | Pass（job-level OS-L1） | [job 145516890407](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890407), `ci-summary-report-run-47470270457.json` | RF #281 gate。MSRV lane は RF #223 系へ routing |

これらは ruviform 共通契約の Pass であり、AudioLens / Synvelis の製品 Oracle、GUI-L2、EXT-L3、cross-consumer tuple acceptance の Pass ではない。

## 4. AudioLens（fixed tuple、consumer-verify artifact）

| case | repo / SHA | OS / feature | level / requirement | expected | observed | verdict | run URL / evidence | Owner routing |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `al-tuple-exact-resolution` | audio-lens `7e120376` + ruviform `8ed7cd7d` | ubuntu-latest / workspace pin | OS-L1 / Required | expected SHA = resolved SHA、ruviform rev exact | `shaMatch=true`、`tuple.ruviformRev` exact、artifact status `pass` | Pass | [run 47486605668](https://github.com/scarecrow173/ruviform/actions/runs/47486605668), `consumer-evidence-audiolens-run-47486605668.json` | RF #281 gate。tuple wiring は consumer-verify workflow。RF #294 は歴史的 owner |
| `al-obs-logging-oracle` | 同上 | ubuntu-latest / `consumer obs oracle` | OS-L1 / Required | `mise run test al-cli --test observability` が logging 既定 OFF、stdout JSON、sink/format/failure を検証 | 13 passed / 0 failed。artifact outcome `pass` | Pass（headless 限定） | [job 145569772362](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772362), artifact case `audiolens-obs-logging-oracle` | AL #127。共通契約不良だけ RF #281 component owner |
| `al-obs-noninterference-oracle` | 同上 | ubuntu-latest / `consumer obs oracle` | OS-L1 / Required | `mise run test al-cli --test obs_noninterference` が f64 解析値、CLI JSON、export、sentinel privacy を検証 | 2 passed / 0 failed。artifact outcome `pass` | Pass（headless 限定） | 同上。artifact case `audiolens-obs-noninterference-oracle` | AL #127 |
| `al-rf628-oracle` | 同上 | ubuntu-latest / deterministic backend | OS-L1 / Required | `mise run test al-analysis --test rf628_oracle` が f64/長尺/gap/NaN oracle を検証 | artifact outcome `pass`、fixture `ruviform-audio-test-0.1.0@8ed7cd7d` | Pass（supporting evidence） | 同上。artifact case `audiolens-rf628-oracle` | AL #127。fixture 側は RF #628 |
| `al-failure-degradation-separation` | 同上 | ubuntu-latest / logging failure oracle | OS-L1 / Required | failure / degradation が独立 lane または machine-readable case として分離されている | logging test 内で failure case は pass したが、独立 lane として分離されていない | NotRun | artifact 全体。`expected` / `observed` は null | AL #127。schema/ingest は consumer-verify workflow + evidence.mjs（RF #294 は歴史的 owner） |
| `al-exact-consumer-ci` | audio-lens `7e120376` | consumer repo CI | OS-L1 / Required | exact SHA の consumer-local Full CI | `ci-issue-tracker-reconcile` run のみ。Full CI run なし | NotRun | [run 47497113333](https://github.com/scarecrow173/audio-lens/actions/runs/47497113333) | AL #127 |
| `al-gui-consumer-side` | audio-lens `7e120376` + ruviform `8ed7cd7d` | ubuntu-latest / normal View・Domain headless | OS-L1 / Required | consumer 通常 UI fixture を実行 | artifact outcome `not_run`、fixture 未実装 | NotRun | artifact case `audiolens-gui-consumer-side` | AL #127 |
| `al-gui-real-window` | 同上 | Windows real window を要求。run 環境は ubuntu headless | GUI-L2 / Required | 実 Window / 入力 / focus / 画素 / receipt を観測 | artifact outcome `unsupported`（ubuntu headless capability）。Windows 実走証拠なし | Unsupported（acceptance は NotRun） | artifact case `audiolens-gui-real-window` | RF #631 + AL #127 |
| `al-macos-os` | 同上 | macOS OS-L1。run 環境は ubuntu | OS-L1 / Required | exact consumer SHA の macOS native build/test | artifact outcome `unsupported`。consumer-local Full CI も NotRun | Unsupported（acceptance は NotRun） | artifact case `audiolens-macos-os` | AL #127。CI lane owner は consumer-verify workflow（RF #294 は歴史的 owner） |

## 5. Synvelis（fixed tuple、consumer-verify artifact と consumer-local CI）

| case | repo / SHA | OS / feature | level / requirement | expected | observed | verdict | run URL / evidence | Owner routing |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `sv-tuple-exact-resolution` | synvelis `64116fc5` + ruviform `8ed7cd7d` | ubuntu-latest / workspace pin | OS-L1 / Required | expected SHA = resolved SHA、ruviform rev exact | `shaMatch=true`、`tuple.ruviformRev` exact、artifact status `pass` | Pass | [run 47486605668](https://github.com/scarecrow173/ruviform/actions/runs/47486605668), `consumer-evidence-synvelis-run-47486605668.json` | RF #281 gate。tuple wiring は consumer-verify workflow。RF #294 は歴史的 owner |
| `sv-obs-logging-oracle` | 同上 | ubuntu-latest / `consumer obs oracle` | OS-L1 / Required | `mise run test synvelis-app --test logging` が既定 off、precedence、sink mapping、scoped dispatch、degraded sink を検証 | 11 passed / 0 failed。artifact outcome `pass` | Pass（headless 限定） | [job 145569772384](https://github.com/scarecrow173/ruviform/actions/runs/47486605668/job/145569772384), artifact case `synvelis-obs-logging-oracle` | SV #28 |
| `sv-obs-noninterference-oracle` | 同上 | ubuntu-latest / deterministic scripted backend | OS-L1 / Required | `mise run test synvelis-app --test obs_noninterference` が record→commit→save→reload、RT allocation/drop、sentinel privacy を検証 | 1 passed / 0 failed。artifact outcome `pass` | Pass（headless 限定） | 同上。artifact case `synvelis-obs-noninterference-oracle` | SV #28 |
| `sv-rf628-oracle` | 同上 | ubuntu-latest / deterministic backend | OS-L1 / Required | `mise run test synvelis-recording --test rf628_oracle` が録音 PCM / commit / reload / fault recovery を検証 | artifact outcome `pass`、fixture `ruviform-audio-test-0.1.0@8ed7cd7d` | Pass（supporting evidence） | 同上。artifact case `synvelis-rf628-oracle` | SV #28。fixture 側は RF #628 |
| `sv-rf628-oracle-rt-alloc` | 同上 | ubuntu-latest / deterministic scripted callback | OS-L1 / Required | `mise run test synvelis-recording --test rf628_oracle_rt_alloc` が alloc/drop を検証 | artifact outcome `pass` | Pass（supporting evidence。実 device performance ではない） | 同上。artifact case `synvelis-rf628-oracle-rt-alloc` | SV #28。fixture 側は RF #628 |
| `sv-exact-consumer-ci` | synvelis `64116fc5` | consumer repo CI、3OS | OS-L1 / Required | exact SHA で Full CI の required lane が成功 | run `47486602813` success。14 jobs success。`verify-macos`・`rt-verify` を含む | Pass（consumer-local CI の範囲） | [run 47486602813](https://github.com/scarecrow173/synvelis/actions/runs/47486602813), [ci-summary job 145582068916](https://github.com/scarecrow173/synvelis/actions/runs/47486602813/job/145582068916) | SV #28 |
| `sv-failure-degradation-separation` | synvelis `64116fc5` + ruviform `8ed7cd7d` | ubuntu-latest / logging failure oracle | OS-L1 / Required | failure / degradation が独立 lane または machine-readable case として分離されている | logging test 内で degraded sink case は pass したが、独立 lane として分離されていない | NotRun | artifact 全体。`expected` / `observed` は null | SV #28。schema/ingest は consumer-verify workflow + evidence.mjs（RF #294 は歴史的 owner） |
| `sv-gui-consumer-side` | 同上 | ubuntu-latest / normal View・Domain headless | OS-L1 / Required | consumer 通常 UI fixture を実行 | artifact outcome `not_run`、fixture 未実装 | NotRun | artifact case `synvelis-gui-consumer-side` | SV #176/#177。製品 Oracle owner は SV #28 |
| `sv-gui-real-window` | 同上 | Windows real window を要求。run 環境は ubuntu headless | GUI-L2 / Required | 実 Window / 入力 / focus / 画素 / receipt を観測 | artifact outcome `unsupported`（ubuntu headless capability）。Windows 実走証拠なし | Unsupported（acceptance は NotRun） | artifact case `synvelis-gui-real-window` | RF #631 + SV #176/#177 |
| `sv-plugin-native-dock` | 同上 | Windows real ABI plugin / Native Dock を要求。run 環境は ubuntu headless | EXT-L3 / Required | 実 ABI Test Plugin、本番 Host、Native Dock、画素/resize/focus/crash/RT を観測 | artifact outcome `unsupported` | Unsupported（acceptance は NotRun） | artifact case `synvelis-plugin-native-dock` | RF #630 + SV #176（RF #388/#389 は歴史的 owner） |
| `sv-macos-os-consumer-verify` | 同上 | macOS OS-L1。run 環境は ubuntu | OS-L1 / Required | exact consumer SHA の macOS native build/test | consumer-verify artifact outcome `unsupported` | Unsupported（artifact lane） | artifact case `synvelis-macos-os` | SV #28。CI lane owner は consumer-verify workflow（RF #294 は歴史的 owner） |
| `sv-macos-os-exact-ci` | synvelis `64116fc5` | macOS OS-L1 | OS-L1 / Required | exact SHA consumer-local CI で macOS verify success | `verify-macos` job success | Pass（consumer-local CI の範囲） | [job 145569617921](https://github.com/scarecrow173/synvelis/actions/runs/47486602813/job/145569617921) | SV #28 |

## 6. Cross-cutting acceptance rows

| case | repo / SHA | OS / feature | level / requirement | expected | observed | verdict | run URL / evidence | Owner routing |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `x-per-case-expected-observed-ingest` | fixed tuple 全体 | consumer-verify evidence schema v2 | OS-L1 / Required | OBS case ごとに `fixture_version` / `expected` / `observed` が機械可読で入る | OBS lane の `expected` / `observed` / `fixture_version` は null または未接続 | NotRun | 両 consumer evidence artifact | consumer-verify workflow + evidence.mjs。Consumer emitter は AL #127 / SV #28。RF #294 は歴史的 owner |
| `x-rf294-formal-handoff` | fixed tuple 全体 | candidate tuple / owner routing | Required | AL/SV 別の case verdict、run URL、owner、re-run 条件を後続 candidate tuple gate へ引き渡す | RF #294 と RF #219 は CLOSED。本 slice は successor routing を consumer-verify workflow / daily-ci / evidence.mjs aggregate に固定し、機械可読 aggregate を用意した。formal acceptance は未実施 | NotRun | `docs/designs/issue-281-obs-consumer-oracle-lanes.md` の handoff/successor 追記、`consumer-evidence-cross-consumer-aggregate-run-47486605668.json` | RF #281 gate owner。tuple wiring は consumer-verify workflow、scheduling は daily-ci、aggregate は evidence.mjs |
| `x-windows-gui-l2-final` | fixed tuple 全体 | Windows real window | GUI-L2 / Required | AL/SV それぞれの実 Window evidence | AL/SV とも `gui-consumer-side` NotRun、`gui-real-window` unsupported。headless semantic/boundary pass は代用しない | NotRun | 両 consumer evidence artifact | RF #631 + AL #127 + SV #176/#177 |
| `x-windows-ext-l3-final` | fixed tuple 全体 | virtual OS endpoint / real ABI plugin / Native Dock | EXT-L3 / Required | Windows 本番 OS API・実 ABI Test Plugin・Native Dock evidence | `plugin-native-dock` unsupported。Audio Device / endpoint / ABI / Dock evidence なし | NotRun | 両 consumer evidence artifact | RF #629/#630/#631 + SV #176。該当製品 owner |
| `x-macos-linux-l2l3` | fixed tuple 全体 | macOS / Linux GUI-L2 / EXT-L3 | Deferred / NotRun | 利用要件発生時に再開 | 現行 policy では Deferred。未実走 | NotRun | POLICIES §2 | 利用機能 owner |
| `x-tuple-currency` | fixed tuple vs current main | candidate pin | Required | acceptance candidate は current main と両 consumer current main を明示した新 tuple | fixed tuple は RF 38、AL 16、SV 87 commit 古い。re-pin 未実施 | NotRun | §1 の照合値 | consumer-verify workflow + daily-ci decide-consumer-verify（RF #294 は歴史的 owner）。本 slice では re-pin しない |
| `x-rf281-overall-acceptance` | fixed tuple 全体 | OBS-06 acceptance | Required | Required case が pass、NotRun/Fail/Unsupported に owner と再検証条件がある | headless OS-L1 oracle は pass。Windows GUI-L2/EXT-L3、AL exact Full CI、formal handoff、per-case ingest、re-pin が残る | NotRun | 本 ledger 全体 | RF #281 gate owner |

## 7. Current main reference（fixed tuple verdict に混ぜない）

| case | repo / SHA | observed | verdict | evidence | 注意 |
| --- | --- | --- | --- | --- | --- |
| `rf-current-main-obs-feature-matrix-ubuntu` | ruviform `627b2929` | `observability-verify (ubuntu-latest)` success、checkout SHA exact | Pass（current main reference） | [job 148025336833](https://github.com/scarecrow173/ruviform/actions/runs/48007921414/job/148025336833), `checkout-sha-observability-verify-ubuntu-latest-run-48007921414.txt` | fixed tuple `8ed7cd7d` の証拠ではない |
| `rf-current-main-obs-feature-matrix-windows` | ruviform `627b2929` | `observability-verify (windows-latest)` success、checkout SHA exact | Pass（current main reference） | [job 148025391238](https://github.com/scarecrow173/ruviform/actions/runs/48007921414/job/148025391238), `checkout-sha-observability-verify-windows-latest-run-48007921414.txt` | 同上 |
| `rf-current-main-obs-feature-matrix-macos` | ruviform `627b2929` | `observability-verify-macos` success、checkout SHA exact | Pass（current main reference） | [job 148025382920](https://github.com/scarecrow173/ruviform/actions/runs/48007921414/job/148025382920), `checkout-sha-observability-verify-macos-run-48007921414.txt` | 同上 |

current main reference は ruviform 共通契約だけの証拠であり、両 consumer の cross-consumer evidence、AudioLens / Synvelis exact tuple evidence、GUI-L2/EXT-L3 の代替ではない。fixed tuple の verdict 集計にも含めない。

## 8. 集計と残件

機械可読 cross-consumer aggregate は `consumer-evidence-cross-consumer-aggregate-run-47486605668.json`（SHA-256 `528d4d87a153895c335c0b3e89330813b122901304519beb6614fa1a5737922b`）である。入力は run `47486605668` attempt `1` の両 consumer artifact であり、ruviform candidate `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、AL resolved `7e1203765bd9b2f89760f824176c960dc010795d`、SV resolved `64116fc51fb1c9dd386b20c26db961ab2792b5ab`、contract `consumer-verify-tuple/v2` が一致する。47 lane rows の verdict 件数は AudioLens `Pass 18 / Fail 0 / NotRun 2 / Unsupported 2`、Synvelis `Pass 20 / Fail 0 / NotRun 2 / Unsupported 3` である。`cases[].key` は consumer、case、tuple、fixture version、OS/Arch ごとに verdict を保持する。run 47486605668 の lane rows には `arch` / `os_ver` がなく、OBS oracle rows には `fixture_version` がないため、該当値は推測せず null である。

fixed tuple に帰属する主要 verdict は次のとおりである。Pass は行の限定条件付き Pass であり、overall acceptance ではない。

| verdict | 件数（本 ledger §3〜§6 の fixed tuple rows） | 主な case |
| --- | ---: | --- |
| Pass | 16 | RF 3OS feature matrix、RT/MSRV、AL/SV OBS headless oracle、tuple exact resolution、SV exact consumer CI など |
| Fail | 0 | なし |
| NotRun | 12 | AL exact Full CI、failure 分離、consumer-side GUI、formal handoff、per-case ingest、最終 L2/L3、re-pin、overall acceptance など |
| Unsupported | 5 | ubuntu headless / cross-OS artifact lane の `gui-real-window`、`plugin-native-dock`、`macos-os` など。acceptance としては NotRun 扱いのものを含む |

残件は、Windows GUI-L2/EXT-L3、AudioLens exact Full CI、per-case expected/observed ingest、formal cross-consumer acceptance、current main/consumer に対する re-pin である。`8ed7cd7d` tuple の Pass は current main 受入へ転用しない。GUI-L2/EXT-L3 はこの evidence slice では実行していないため `NotRun` であり、人手確認時は interactive Windows 環境で RF #631/#630/#629 lane と各 consumer 製品画面を対象 tuple で再検証する。
