# OBS-06 formal acceptance ledger — fixed tuple 2cd871a5

2026-12-09 UTC の positive real-emitter evidence slice。ruviform PR #1243 の per-case ingest、audio-lens PR #391、synvelis PR #943 の emitter が main に入った状態で、既存 `consumer-verify` workflow の run `48384770194` attempt `1` から採取した台帳である。consumer repo のコードは変更していない。aggregate JSON の verdict と owner routing を再解釈せず、workflow 集約 status を overall acceptance と混同しない。

## 1. Fixed tuple と evidence 採取

| element | value |
| --- | --- |
| ruviform candidate | `2cd871a5e17f0728cd93f59050b5d004e91231bf`（dispatch 時点の `origin/main`） |
| audio-lens resolved | `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0`（requested=expected=resolved、`shaMatch=true`） |
| synvelis resolved | `43684a6c2dcfc398f422b19951338224f0b70a43`（requested=expected=resolved、`shaMatch=true`） |
| contract | `consumer-verify-tuple/v2` |
| workflow run | [run 48384770194](https://github.com/scarecrow173/ruviform/actions/runs/48384770194), attempt `1`, event `workflow_dispatch`, conclusion `success` |
| dispatch inputs | `ruviform_rev=2cd871a5e17f0728cd93f59050b5d004e91231bf`, `audiolens_ref=audiolens_expected_sha=3d117bafbb2d69ddb78baa8f98c59bffa4664ed0`, `synvelis_ref=synvelis_expected_sha=43684a6c2dcfc398f422b19951338224f0b70a43`, extra tasks なし |
| jobs | [preflight 148592127157](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148592127157), [verify-audiolens 148592519915](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148592519915), [verify-synvelis 148592519964](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148592519964), [summary 148601287033](https://github.com/scarecrow173/ruviform/actions/runs/48384770194/job/148601287033) |

audio-lens resolved SHA は PR #391 merge commit と同一である。synvelis resolved SHA は PR #943 merge commit `a2dc384fabe59a373aee7ab3d50dc9ff598638a6` を ancestor に持つ main commit である（ahead 18 / behind 0）。consumer-verify は scratch checkout 内でだけ candidate `2cd871a5` へ pin し直した。consumer repo へは残っていない。

| artifact name | artifact id | saved file | SHA-256 |
| --- | ---: | --- | --- |
| `consumer-evidence-audiolens-attempt-1` | 16325128960 | `consumer-evidence-audiolens-run-48384770194.json` | `a6bb13e4779002d55f1d926539c4df002154f4b82232bac176fa47cb4450106d` |
| `consumer-evidence-synvelis-attempt-1` | 16326544267 | `consumer-evidence-synvelis-run-48384770194.json` | `324e54c31e9ed75d972afa2565414cf231b23ec66e3aabf2775720555cc4ba26` |
| `consumer-evidence-cross-consumer-aggregate-attempt-1` | 16325474404 | `consumer-evidence-cross-consumer-aggregate-run-48384770194.json` | `57c8ada89d4357f5150e56cba69d75157cb5325ecd4e35d25b951ea263dcf466` |

## 2. 判定規則

- 本 ledger §8 の case 表は aggregate JSON の `outcome` / `verdict` / `owner_routing` をそのまま転記する。`pass→Pass`、`fail→Fail`、`not_run/skipped→NotRun`、`unsupported→Unsupported` の写像を超えて意味を足さない。
- run conclusion と両 consumer の workflow status は `success/pass` だが、これは job 集約値である。Required case ごとの受入、3OS OS-L1、Windows GUI-L2/EXT-L3、製品 acceptance の Pass ではない。
- `obsCases` は実 emitter の per-case evidence であり、`cases` / `caseVerdicts` / workflow status / overall acceptance に昇格しない。`emitter_result` の意味論は consumer oracle に帰属し、ruviform 側で `expected` と `observed` の一致から再判定しない。
- ubuntu headless の capability 不足による `Unsupported` は artifact verdict として保持する。formal acceptance では該当 Windows/macOS 実走がない限り Required acceptance を満たさない。Pass にしない。
- AudioLens の結果を Synvelis へ、Synvelis の結果を AudioLens へ転用しない。ruviform 共通 harness の自己検証も consumer acceptance へ転用しない。

## 3. Positive/negative control と verdict 件数

positive control は実 emitter artifact である。詳細な assertion transcript は `positive-real-emitter-validation-run-48384770194.txt`、run/artifact 記録は `obs-positive-real-emitter.md` にある。aggregate `obsCases` は 30 行で、`fixture_version` / structured JSON の `expected` / `observed` / case identity / tuple / run / attempt / owner routing が consumer evidence から aggregate まで保持された。`fixture_version` は AudioLens 15 行で non-null、Synvelis 15 行で explicit null である。null を推測で埋めていない。30 行中 14 行（AudioLens 1 / Synvelis 13）は `expected` と `observed` の raw JSON が一致しないが、consumer emitter が predicate/condition と measured actual を別 shape で出す設計であり、すべて `emitter_result=pass` である。raw JSON equality から verdict を再判定していない。

negative control は `mise run test-ci-consumer-verify` の contract test で確認した。malformed JSON、tuple/run/attempt/lane/consumer identity mismatch、schema incompatibility、duplicate case、unknown field、missing expected が finalize fail-closed であること、artifact 不在時に lane outcome から値を推測しないことが pass した。

| consumer | Pass | Fail | NotRun | Unsupported |
| --- | ---: | ---: | ---: | ---: |
| audiolens | 18 | 0 | 2 | 2 |
| synvelis | 20 | 0 | 2 | 3 |

## 4. Issue #281 受入条件への照合

| case | verdict | evidence / observed | owner / 再検証条件 |
| --- | --- | --- | --- |
| successor tuple/result/owner routing | Pass（機構接続に限定） | aggregate schema v1 が同一 run/attempt/candidate を fail-closed 照合し、consumer 別 verdict、`ownerRouting`、case ごとの `owner_routing` を出力した | tuple wiring は `consumer-verify.yml`、scheduling は `daily-ci.yml decide-consumer-verify`、aggregate は `ci/consumer-verify/evidence.mjs aggregate`。RF #219/#294 は歴史的 owner |
| AL OBS logging oracle（Linux headless） | Pass（OS-L1 deterministic に限定） | `audiolens-obs-logging-oracle` pass。13 emitter rows が aggregate まで保持された | AL #127。candidate/consumer tuple 変更時は同 tuple で consumer-verify を再 dispatch |
| AL OBS non-interference oracle（f64/CLI/privacy、Linux headless） | Pass（OS-L1 deterministic に限定） | `audiolens-obs-noninterference-oracle` pass。2 emitter rows が aggregate まで保持された | AL #127。同上 |
| SV OBS logging oracle（Linux headless） | Pass（OS-L1 deterministic に限定） | `synvelis-obs-logging-oracle` pass。7 emitter rows が aggregate まで保持された | SV #28。同上 |
| SV OBS non-interference oracle（PCM/RT/Project/privacy、Linux headless） | Pass（OS-L1 deterministic に限定） | `synvelis-obs-noninterference-oracle` pass。8 emitter rows が aggregate まで保持された | SV #28。同上 |
| RF #628 deterministic oracle 接続 | Pass（supporting evidence） | AL `rf628_oracle`、SV `rf628_oracle` / `rf628_oracle_rt_alloc` が pass。fixture version は `ruviform-audio-test-0.1.0@2cd871a5e17f0728cd93f59050b5d004e91231bf` | consumer owners は AL #127 / SV #115。fixture 側は RF #628。実 OS endpoint・実 GUI・実 plugin を意味しない |
| GUI boundary/semantic fake contract | Pass（headless contract に限定） | 両 consumer で `gui-boundary` / `gui-semantic` pass。candidate tree 上の ruviform UI contract を評価 | candidate GUI contract lane。real window/native dock の代用にしない |
| ruviform OBS feature matrix 3OS OS-L1 | NotRun | exact candidate `2cd871a5` に対する ruviform `ci.yml` / Full CI run は採取時点の検索でなし。consumer-verify と `ci-issue-tracker` run のみ。過去 SHA の 3OS pass は転用しない | ruviform `ci.yml` + daily-ci。exact candidate で manual/daily Full CI を実行し、observability 3OS lane と run URL を採取 |
| consumer Linux OS-L1 | Pass（consumer-verify の ubuntu laneに限定） | 両 consumer の manifest pin、lock/single-SHA guard、check/test/build/headless lane が ubuntu-latest / X64 / Ubuntu 26.04.1 LTS で pass | AL #127 / SV #28。tuple 変更時は再 dispatch。Windows/macOS を含まない |
| consumer Windows OS-L1 | NotRun | consumer-verify は ubuntu のみ。2026-12-10 の read-only 再照合では、SV exact SHA の `ci` run [48383058495](https://github.com/scarecrow173/synvelis/actions/runs/48383058495) は completed/failure（macOS 3 lanes cancelled）で、かつ consumer-local pin が fixed tuple candidate と一致しないため cross-tuple Windows evidence に昇格しない。AL exact SHA の Full CI run はなし | AL #127 / SV #28 + consumer `ci.yml`。exact consumer SHA と対象 ruviform tuple が揃う manual/daily Full CI を完了させる |
| consumer macOS OS-L1 | artifact verdict Unsupported、acceptance NotRun | aggregate rows `audiolens-macos-os` / `synvelis-macos-os` は ubuntu runner capability により `unsupported`。SV exact SHA run 48383058495 では `verify-macos` / `gw10-verify-macos` / `ui-verify-macos` が cancelled であり、completed pass evidence ではない。AL exact SHA の completed macOS CI evidence はなし | AL #127 / SV #28。consumer-owned macOS CI lane を exact SHA で完了させる |
| Windows GUI-L2 final | artifact verdict Unsupported、acceptance NotRun | `*-gui-real-window` は ubuntu headless capability により `unsupported`。interactive Windows の exact tuple evidence は未取得 | AL #127、SV #176/#177、RF #631 harness。interactive Windows で exact tuple の real-window consumer acceptance を実行し、その後 consumer-verify を再 dispatch |
| SV plugin/native dock EXT-L3 | artifact verdict Unsupported、acceptance NotRun | `synvelis-plugin-native-dock` は `unsupported`。実 ABI test plugin + 本番 host + native dock の exact tuple evidence は未取得 | SV #176/#177、RF #630 harness。Windows interactive/real ABI lane で exact tuple を検証 |
| RF #629 virtual OS endpoint | NotRun | consumer-verify run は endpoint case を持たない。exact consumer tuple の provisioned virtual endpoint pass はない | RF #629 harness + SV #115/#28（AudioLens は現行では MIDI/Plugin 非提供なら NotApplicable）。provisioned Windows runner で exact tuple を検証 |
| consumer-side normal GUI headless fixture | NotRun | `audiolens-gui-consumer-side` / `synvelis-gui-consumer-side` は fixture 未実装で `not_run` | AL #127、SV #176/#177。fixture 実装後に extra tasks/専用 lane を接続して再 dispatch |
| per-case expected/observed ingest | Pass（positive transport/evidence slice） | 実 emitter 30 rows の `fixture_version` / `expected` / `observed` が consumer evidence `case_results` と aggregate `obsCases` まで保持された。AL 15 rows は non-null fixture、SV 15 rows は explicit null fixture。verdict promotion はない | consumer-verify workflow + evidence.mjs。consumer emitter owner は AL #127 / SV #28。tuple 変更時は同 tuple で再 dispatch |
| formal acceptance overall | NotRun | Required の Windows GUI-L2/EXT-L3、Windows/macOS OS-L1、ruviform exact 3OS CI、consumer exact Full CI、formal cross-consumer handoff が残る。positive emitter rows に Fail はないが、SV exact consumer-local Full CI failure と各種 NotRun/Unsupported を Pass にできない | RF #281 gate owner。本 ledger の gap owner ごとの再検証後、同じまたは更新された fixed tupleで formal acceptanceを再評価 |

## 5. OBS per-case emitter rows

`obsCases` は evidence rows であり、case verdict ではない。expected/observed の完全な JSON 値は aggregate artifact を正本とする。

| consumer | lane case | rows | non-null fixture | null fixture | owner | case ids |
| --- | --- | ---: | ---: | ---: | --- | --- |
| audiolens | `audiolens-obs-logging-oracle` | 13 | 13 | 0 | scarecrow173/audio-lens#127 | `emitted-fields-stay-metadata-sized`, `file-sink-init-failure-degrades-to-stderr`, `al-log-env-activates-logging-without-flags`, `file-sink-emits-span-close-events`, `file-sink-retention-keeps-max-seven-files`, `file-text-format-switch`, `inspect-logs-to-stderr-only-and-keeps-stdout-json`, `flag-overrides-env-and-empty-env-is-off`, `log-flag-enables-stderr-and-file-sinks`, `logging-off-creates-no-log-files`, `malformed-log-options-fail-fast`, `stderr-json-format-switch`, `stderr-sink-emits-span-close-events` |
| audiolens | `audiolens-obs-noninterference-oracle` | 2 | 2 | 0 | scarecrow173/audio-lens#127 | `canonical-projection-preserves-semantic-difference`, `logging-state-does-not-interfere-with-analysis-cli-or-export` |
| synvelis | `synvelis-obs-logging-oracle` | 7 | 0 | 7 | scarecrow173/synvelis#28 | `logging-precedence-cli-over-env`, `logging-default-disabled-off`, `logging-observability-source-counters`, `logging-config-sink-mapping`, `logging-best-effort-sink-degraded-visible`, `logging-scoped-dispatch-writes-file-event`, `logging-global-install-once-and-reports-health` |
| synvelis | `synvelis-obs-noninterference-oracle` | 8 | 0 | 8 | scarecrow173/synvelis#28 | `pcm-media-bytes-equal`, `journal-bytes-equal`, `project-snapshot-bytes-equal`, `commit-result-equal`, `reload-result-equal`, `degraded-file-sink-continues`, `rt-callback-allocation-drop-nonincrease`, `sentinel-privacy-sink-capture` |

## 6. RF #628〜#631 harness 接続状況

| harness | 状態 | exact tuple での意味 | gap / owner |
| --- | --- | --- | --- |
| RF #628 deterministic runtime | CLOSED。consumer canonical oracle へ接続済み | AL/SV の rf628 oracle が passし、fixture version が candidate SHA付きで記録された | OS-L1 deterministic supporting evidence。Windows L2/L3や endpoint/pass の代替ではない |
| RF #629 virtual OS endpoint | CLOSED。manual lane `test-os-endpoint-wiring` 等は存在 | exact tuple artifact に endpoint case はなく、consumer製品 acceptance の evidence はない | provisioned Windows endpoint runner で SV 側 acceptance を実施。AL は非提供機能なら NotApplicable を維持 |
| RF #630 ABI test plugin | CLOSED。fixture/validator/real dock harnessは存在 | SV の native dock row は capability-absent `unsupported` で、exact tuple の製品受入 evidence はない | SV #176/#177 + RF #630。interactive Windows real ABI/native dock lane |
| RF #631 real-window runner | CLOSED。runnerと evidence schema は存在 | AL/SV の real-window row は capability-absent `unsupported` で、exact tuple の製品 GUI evidence はない | AL #127、SV #176/#177 + RF #631。interactive Windows exact tuple lane |

## 7. Owner lane の現況

| owner | issue state | この tuple で確認できたこと | 残件 |
| --- | --- | --- | --- |
| AL #127 | OPEN | exact SHA resolve、Ubuntu OS-L1 lanes、OBS logging/non-interference、rf628 oracle、UI headless boundary/semantic pass、15 real emitter rows | exact Full CI、Windows/macOS L1、consumer-side GUI fixture、Windows real GUI L2 |
| SV #28 | OPEN | exact SHA resolve、Ubuntu OS-L1 lanes、OBS logging/non-interference、rf628 oracle/RT alloc、UI headless boundary/semantic pass、15 real emitter rows | exact Full CI、Windows/macOS L1、Windows GUI-L2/EXT-L3、virtual endpoint、plugin/native dock |
| SV #176/#177 | OPEN | aggregate owner routing が GUI/native dock gap をこの laneへ振り分けた | consumer-side GUI fixture、real-window acceptance、native dock acceptance |
| RF #628〜#631 | CLOSED | harness mechanism は main candidate に存在し、#628 は exact tuple oracle へ接続済み | closed issue を現行 owner に戻さず、consumer product ownerと workflow mechanism で再検証する |

## 8. Aggregate case ledger（verdict は aggregate の値をそのまま転記）

| consumer | case | level / env / requirement | outcome | verdict | owner | reverification |
| --- | --- | --- | --- | --- | --- | --- |
| audiolens | audiolens-dep-access | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-manifest-pin | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-manifest-fetch | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-lock-check | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-check-full | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-cli-smoke-build | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-cli-headless | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-test-full | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-rf628-oracle | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127<br>追加: scarecrow173/ruviform#628 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical rf628 oracle file |
| audiolens | audiolens-obs-logging-oracle | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical OBS oracle file |
| audiolens | audiolens-obs-noninterference-oracle | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical OBS oracle file |
| audiolens | audiolens-ui-vendor-sync | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-rev-vendor | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-ui-setup | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-ui-check | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-ui-test | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-extra-aggregate | OS-L1 / deterministic-backend / Required | skipped | NotRun | scarecrow173/audio-lens#127 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| audiolens | audiolens-gui-boundary | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml candidate GUI contract lane | fix the ruviform candidate GUI contract or the consumer wiring, then re-dispatch consumer-verify for the candidate tuple |
| audiolens | audiolens-gui-semantic | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml candidate GUI contract lane | fix the ruviform candidate GUI contract or the consumer wiring, then re-dispatch consumer-verify for the candidate tuple |
| audiolens | audiolens-gui-consumer-side | OS-L1 / deterministic-backend / Required | not_run | NotRun | scarecrow173/audio-lens#127 | implement or fix the consumer GUI headless fixture, then re-dispatch consumer-verify for the candidate tuple |
| audiolens | audiolens-gui-real-window | GUI-L2 / real-window / Required | unsupported | Unsupported | scarecrow173/audio-lens#127<br>追加: scarecrow173/ruviform#631 | run the owning consumer GUI real-window acceptance lane with the ruviform real-window runner, then re-dispatch consumer-verify for the candidate tuple |
| audiolens | audiolens-macos-os | OS-L1 / physical-device / Required | unsupported | Unsupported | scarecrow173/audio-lens#127 | run the consumer-owned macOS CI lane for the exact consumer SHA, then re-dispatch consumer-verify if the tuple changes |
| synvelis | synvelis-dep-access | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-manifest-pin | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-manifest-fetch | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-rev-check | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-check-full | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-test-full | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-test-rt | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-headless-deps | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-rf628-oracle | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#115<br>追加: scarecrow173/ruviform#628 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical rf628 oracle file |
| synvelis | synvelis-rf628-oracle-rt-alloc | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#115<br>追加: scarecrow173/ruviform#628 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical rf628 oracle file |
| synvelis | synvelis-obs-logging-oracle | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical OBS oracle file |
| synvelis | synvelis-obs-noninterference-oracle | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands; the consumer ref must contain the canonical OBS oracle file |
| synvelis | synvelis-ui-vendor-sync | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-ui-setup | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-ui-check | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-ui-test | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-ui-build | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-rev-full | OS-L1 / deterministic-backend / Required | pass | Pass | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-extra-aggregate | OS-L1 / deterministic-backend / Required | skipped | NotRun | scarecrow173/synvelis#28 | re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands |
| synvelis | synvelis-gui-boundary | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml candidate GUI contract lane | fix the ruviform candidate GUI contract or the consumer wiring, then re-dispatch consumer-verify for the candidate tuple |
| synvelis | synvelis-gui-semantic | OS-L1 / deterministic-backend / Required | pass | Pass | .github/workflows/consumer-verify.yml candidate GUI contract lane | fix the ruviform candidate GUI contract or the consumer wiring, then re-dispatch consumer-verify for the candidate tuple |
| synvelis | synvelis-gui-consumer-side | OS-L1 / deterministic-backend / Required | not_run | NotRun | scarecrow173/synvelis#176 / scarecrow173/synvelis#177 | implement or fix the consumer GUI headless fixture, then re-dispatch consumer-verify for the candidate tuple |
| synvelis | synvelis-gui-real-window | GUI-L2 / real-window / Required | unsupported | Unsupported | scarecrow173/synvelis#176 / scarecrow173/synvelis#177<br>追加: scarecrow173/ruviform#631 | run the owning consumer GUI real-window acceptance lane with the ruviform real-window runner, then re-dispatch consumer-verify for the candidate tuple |
| synvelis | synvelis-plugin-native-dock | EXT-L3 / test-plugin / Required | unsupported | Unsupported | scarecrow173/synvelis#176 / scarecrow173/synvelis#177<br>追加: scarecrow173/ruviform#630 | run the owning consumer plugin/native-dock acceptance lane with the ruviform ABI plugin lane, then re-dispatch consumer-verify for the candidate tuple |
| synvelis | synvelis-macos-os | OS-L1 / physical-device / Required | unsupported | Unsupported | scarecrow173/synvelis#28 | run the consumer-owned macOS CI lane for the exact consumer SHA, then re-dispatch consumer-verify if the tuple changes |

## 9. 集計と残件

機械可読 cross-consumer aggregate は `consumer-evidence-cross-consumer-aggregate-run-48384770194.json`（SHA-256 `57c8ada89d4357f5150e56cba69d75157cb5325ecd4e35d25b951ea263dcf466`）である。入力は run `48384770194` attempt `1` の両 consumer artifact であり、ruviform candidate `2cd871a5e17f0728cd93f59050b5d004e91231bf`、AL resolved `3d117bafbb2d69ddb78baa8f98c59bffa4664ed0`、SV resolved `43684a6c2dcfc398f422b19951338224f0b70a43`、contract `consumer-verify-tuple/v2` が一致する。47 lane rows の verdict 件数は AudioLens `Pass 18 / Fail 0 / NotRun 2 / Unsupported 2`、Synvelis `Pass 20 / Fail 0 / NotRun 2 / Unsupported 3` である。

本 slice で `per-case expected/observed ingest` は positive real-emitter evidence に限り Pass へ更新した。一方、formal acceptance overall は NotRun のままである。残件は、Windows GUI-L2/EXT-L3、Windows/macOS OS-L1、ruviform exact 3OS CI、consumer exact Full CI、formal cross-consumer handoff である。GUI-L2/EXT-L3 はこの evidence slice では実行していないため `NotRun` であり、人手確認時は interactive Windows 環境で RF #631/#630/#629 lane と各 consumer 製品画面を対象 tuple で再検証する。


## 10. 2026-12-10 immutable reference snapshot / handoff 再照合

PR #1250 の fixed-tuple evidence を、新しい cross-consumer 実測なしで検証時点の contract と再照合した。machine-readable handoff payload は `obs06-acceptance-handoff-2cd871a5.json`、人向け索引は `obs06-acceptance-handoff-2cd871a5.md`、snapshot contract transcript は `snapshot-contract-validation-run-48384770194.txt`、final-head verification logs は `final-head-validation/` に記録する。payload は 47 lane verdict rows、30 OBS emitter evidence rows、54 handoff case rows を保持し、emitter rows の verdict promotion は行わない。

mutable な `current` を provenance には使わない。reference snapshot は 2026-12-10T07:00:26Z に観測した exact values に固定する。ruviform main は `e1fea42ac38632cf3ee6bf7286bbe53fa1f4ffb9`、AudioLens main は `209264601e027353fcf3c7684e7a7520996237ab`、Synvelis main は `72beaecd94ad1a2bfb82fe32721d680b3a15619a`、両 consumer の Cargo.lock ruviform pin は `f72495a52476ce70d12b40291a17817b1de78215` だった。後続 main/lock 更新はこの provenance を書き換えず、別 snapshot として再採取する。

contract 照合では、保存済み両 consumer evidence artifact から検証時点の `ci/consumer-verify/evidence.mjs` で aggregate を再生成し、47 lane rows / 30 obsCases が一致、`generatedAt` を除く stable content は structured JSON comparison で一致した。`.github/workflows/consumer-verify.yml` と `ci/consumer-verify/`、ならびに `crates/ruviform-observability` / `crates/ruviform-rt` / `crates/ruviform-audio-test` は candidate `2cd871a5` と snapshot ruviform main `e1fea42a` の間で diff がない。したがって positive transport は検証時点の ingest/aggregate contract と互換だが、tuple 自体は snapshot reference ではない。

tuple currency は次の通り。ruviform evidence candidate `2cd871a5` は両 consumer lock pin `f72495a5` から 11 commits behind、snapshot ruviform main `e1fea42a` から 16 commits behind。AudioLens evidence SHA `3d117baf` は snapshot main `20926460` から 15 commits behind、Synvelis evidence SHA `43684a6c` は snapshot main `72beaecd` から 13 commits behind。fixed tuple の Pass を snapshot reference や後続 main へ転用せず、reference-snapshot acceptance は `NotRun` のままとする。再検証条件は、新しい ruviform candidate と両 consumer resolved SHA を同一 run/attempt で固定して consumer-verify を再 dispatch することである。

run lookup completed 2026-12-10T07:01:45Z の read-only snapshot では、ruviform exact candidate と lock pin `f72495a5` に Full CI evidence はなく、snapshot ruviform main `e1fea42a` には ci-issue-tracker-reconcile run [48463131290](https://github.com/scarecrow173/ruviform/actions/runs/48463131290) のみあった。AudioLens exact evidence SHA に Full CI evidence はなく、snapshot main `20926460` には ci-issue-tracker-reconcile run [48463647415](https://github.com/scarecrow173/audio-lens/actions/runs/48463647415) のみあった。Synvelis snapshot main `72beaecd` に run はなく、exact evidence SHA `43684a6c` では run [48383058495](https://github.com/scarecrow173/synvelis/actions/runs/48383058495) が completed/failure で、`verify-macos` / `gw10-verify-macos` / `ui-verify-macos` の cancelled を ci-summary が fail-closed で検出した。この failure は製品 defect とは断定せず、consumer-local Full CI acceptance row の `Fail` として SV #28 に route する。formal acceptance overall は `NotRun` のままであり、Issue #281 は close しない。

final-head verification は provenance 契約（`docs/designs/issue-281-obs-consumer-oracle-lanes.md`「追記: provenance 契約」）に従い、verified subject と evidence commit を分離して記録する。`final-head-validation/verification-manifest.json`（schemaVersion 3）が verified subject `29b0567963f6bb12d96f96377454f27a92718b74` / tree `389d51cd5d0db1d09e2c69266999be3fe33a345f` / run `rf281-final-29b05679-20261210T203307Z`、command log、exit code、strict ingest の input artifact SHA-256/git blob SHA、scope-equivalence の判定規則を保持する。evidence commit は検証済み subject SHA を記録し、自身の SHA は embed しない。subject→head の差分が verification input（production code / build config / deps / workflow / 検証 script / fixture / 期待値 / 入力 artifact / 集約判定ロジック）に触れないことは `node evidence/rf281/verify-provenance.mjs` が再計算し、`EquivalentToVerifiedSubject` と記録する。最終 head の外部 attestation は evidence head への ci.yml dispatch で行い、attestation 専用の commit 連鎖は作らない。前回 binding（validated head `e4a82c8b` / run `rf281-final-e4a82c8b-20261210T104900Z` / CI run 48497165341、evidence head `471a8d28`）は、origin/main merge が verification input を変更したため superseded であり、その CI artifact は履歴として `evidence/rf281/` に残る。Pass の主語を曖昧な branch 名ではなく exact commit/tree に固定する点は変わらない。
