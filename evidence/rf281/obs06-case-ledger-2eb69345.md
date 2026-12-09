# OBS-06 formal acceptance ledger — fixed tuple 2eb69345

2026-12-09 の formal acceptance slice。PR #1235 で追加された cross-consumer aggregate / owner routing を、PR #1235 merge 後 main SHA と両 consumer main resolved SHA の固定 tuple へ適用した結果の台帳である。consumer repo のコードは変更していない。aggregate JSON の verdict を再解釈せず、workflow 集約 status を overall acceptance と混同しない。

## 1. Fixed tuple と evidence 採取

| element | value |
| --- | --- |
| ruviform candidate | `2eb693451e7237fe3d5599b1957ea596349705e9`（PR #1235 merge commit。採取時点の `origin/main` と一致） |
| audio-lens resolved | `e9f211a36c5c7f997cbf654f77b772a379d5d91c`（requested=expected=resolved、`shaMatch=true`） |
| synvelis resolved | `1ace6465a5605fac327481e7a149a1a3fc2dcc7b`（requested=expected=resolved、`shaMatch=true`） |
| contract | `consumer-verify-tuple/v2` |
| workflow run | [run 48317121569](https://github.com/scarecrow173/ruviform/actions/runs/48317121569), attempt `1`, event `workflow_dispatch`, conclusion `success` |
| dispatch inputs | `ruviform_rev=2eb693451e7237fe3d5599b1957ea596349705e9`, `audiolens_ref=audiolens_expected_sha=e9f211a36c5c7f997cbf654f77b772a379d5d91c`, `synvelis_ref=synvelis_expected_sha=1ace6465a5605fac327481e7a149a1a3fc2dcc7b`, extra tasks なし |
| jobs | [preflight 148349417265](https://github.com/scarecrow173/ruviform/actions/runs/48317121569/job/148349417265), [verify-synvelis 148349823607](https://github.com/scarecrow173/ruviform/actions/runs/48317121569/job/148349823607), [verify-audiolens 148349823662](https://github.com/scarecrow173/ruviform/actions/runs/48317121569/job/148349823662), [summary 148357920492](https://github.com/scarecrow173/ruviform/actions/runs/48317121569/job/148357920492) |

consumer main のもともとの `Cargo.lock` は AudioLens が ruviform `39d245889dc875c47ccc6efa29f1fe2522fdc0d9`、Synvelis が `437aaa8ab81a23c92915573dcd56c50fbb817899` を指していた。consumer-verify は scratch checkout 内でだけ candidate `2eb69345` へ pin し直した。consumer repo へは残っていない。

| artifact name | artifact id | saved file | SHA-256 |
| --- | ---: | --- | --- |
| `consumer-evidence-audiolens-attempt-1` | 16292917237 | `consumer-evidence-audiolens-run-48317121569.json` | `d4a8586f7ff60977ad32457903958fc28182ce771d4d08bf02b2ab012d16fe2a` |
| `consumer-evidence-synvelis-attempt-1` | 16294190664 | `consumer-evidence-synvelis-run-48317121569.json` | `c7ca570be7a7474732fdf0a4244b3cc0dc0648a8be0f9d284e0f04dd26e7bc92` |
| `consumer-evidence-cross-consumer-aggregate-attempt-1` | 16293767197 | `consumer-evidence-cross-consumer-aggregate-run-48317121569.json` | `b7bb8ffc5bf5fa5a0c4012a4732eb6a1daaee2246205796355faaf5419d8508d` |

## 2. 判定規則

- 本 ledger §7 の case 表は aggregate JSON の `outcome` / `verdict` / `owner_routing` をそのまま転記する。`pass→Pass`、`fail→Fail`、`not_run/skipped→NotRun`、`unsupported→Unsupported` の写像を超えて意味を足さない。
- run conclusion と両 consumer の workflow status は `success/pass` だが、これは job 集約値である。Required case ごとの受入、3OS OS-L1、Windows GUI-L2/EXT-L3、製品 acceptance の Pass ではない。
- ubuntu headless の capability 不足による `Unsupported` は artifact verdict として保持する。formal acceptance では該当 Windows/macOS 実走がない限り Required acceptance を満たさない。Pass にしない。
- AudioLens の結果を Synvelis へ、Synvelis の結果を AudioLens へ転用しない。ruviform 共通 harness の自己検証も consumer acceptance へ転用しない。

## 3. Aggregate verdict 件数

| consumer | Pass | Fail | NotRun | Unsupported |
| --- | ---: | ---: | ---: | ---: |
| audiolens | 18 | 0 | 2 | 2 |
| synvelis | 20 | 0 | 2 | 3 |

## 4. Issue #281 受入条件への照合

| case | verdict | evidence / observed | owner / 再検証条件 |
| --- | --- | --- | --- |
| successor tuple/result/owner routing | Pass（機構接続に限定） | aggregate schema v1 が同一 run/attempt/candidate を fail-closed 照合し、consumer 別 verdict、`ownerRouting`、case ごとの `owner_routing` を出力した | tuple wiring は `consumer-verify.yml`、scheduling は `daily-ci.yml decide-consumer-verify`、aggregate は `ci/consumer-verify/evidence.mjs aggregate`。RF #219/#294 は歴史的 owner |
| AL OBS logging oracle（Linux headless） | Pass（OS-L1 deterministic に限定） | `audiolens-obs-logging-oracle` pass。canonical file `crates/al-cli/tests/observability.rs` が exact SHA に存在し probe→run→record された | AL #127。candidate/consumer tuple 変更時は同 tuple で consumer-verify を再 dispatch |
| AL OBS non-interference oracle（f64/CLI/privacy、Linux headless） | Pass（OS-L1 deterministic に限定） | `audiolens-obs-noninterference-oracle` pass。canonical file `crates/al-cli/tests/obs_noninterference.rs` | AL #127。同上 |
| SV OBS logging oracle（Linux headless） | Pass（OS-L1 deterministic に限定） | `synvelis-obs-logging-oracle` pass。canonical file `crates/synvelis-app/tests/logging.rs` | SV #28。同上 |
| SV OBS non-interference oracle（PCM/RT/Project/privacy、Linux headless） | Pass（OS-L1 deterministic に限定） | `synvelis-obs-noninterference-oracle` pass。canonical file `crates/synvelis-app/tests/obs_noninterference.rs` | SV #28。同上 |
| RF #628 deterministic oracle 接続 | Pass（supporting evidence） | AL `rf628_oracle`、SV `rf628_oracle` / `rf628_oracle_rt_alloc` が pass。fixture version は `ruviform-audio-test-0.1.0@2eb693451e7237fe3d5599b1957ea596349705e9` | consumer owners は AL #127 / SV #28。fixture 側は RF #628。実 OS endpoint・実 GUI・実 plugin を意味しない |
| GUI boundary/semantic fake contract | Pass（headless contract に限定） | 両 consumer で `gui-boundary` / `gui-semantic` pass。candidate tree 上の ruviform UI contract を評価 | candidate GUI contract lane。real window/native dock の代用にしない |
| ruviform OBS feature matrix 3OS OS-L1 | NotRun | exact candidate `2eb69345` に対する ruviform `ci.yml` / Full CI run はなし。consumer-verify と `ci-issue-tracker` run のみ。過去 SHA の 3OS pass は転用しない | ruviform `ci.yml` + daily-ci。exact candidate で manual/daily Full CI を実行し、observability 3OS lane と run URL を採取 |
| consumer Linux OS-L1 | Pass（consumer-verify の ubuntu laneに限定） | 両 consumer の manifest pin、lock/single-SHA guard、check/test/build/headless lane が ubuntu-latest / X64 / Ubuntu 26.04.1 LTS で pass | AL #127 / SV #28。tuple 変更時は再 dispatch。Windows/macOS を含まない |
| consumer Windows OS-L1 | NotRun | consumer-verify は ubuntu のみ。exact consumer SHA の consumer-local Full CI run は AL/SV とも 0 件 | AL #127 / SV #28 + consumer `ci.yml`。exact SHA で manual/daily Full CI を実行 |
| consumer macOS OS-L1 | artifact verdict Unsupported、acceptance NotRun | aggregate rows `audiolens-macos-os` / `synvelis-macos-os` は ubuntu runner capability により `unsupported`。exact consumer SHA の macOS CI evidence はなし | AL #127 / SV #28。consumer-owned macOS CI lane を exact SHA で実行 |
| Windows GUI-L2 final | artifact verdict Unsupported、acceptance NotRun | `*-gui-real-window` は ubuntu headless capability により `unsupported`。interactive Windows の exact tuple evidence は未取得 | AL #127、SV #176/#177、RF #631 harness。interactive Windows で exact tuple の real-window consumer acceptance を実行し、その後 consumer-verify を再 dispatch |
| SV plugin/native dock EXT-L3 | artifact verdict Unsupported、acceptance NotRun | `synvelis-plugin-native-dock` は `unsupported`。実 ABI test plugin + 本番 host + native dock の exact tuple evidence は未取得 | SV #176/#177、RF #630 harness。Windows interactive/real ABI lane で exact tuple を検証 |
| RF #629 virtual OS endpoint | NotRun | consumer-verify run は endpoint case を持たない。rf629 の歴史 evidence には unprovisioned host の honest NotRun が残り、exact consumer tuple の provisioned virtual endpoint pass はない | RF #629 harness + SV #115/#28（AudioLens は現行では MIDI/Plugin 非提供なら NotApplicable）。provisioned Windows runner で exact tuple を検証 |
| consumer-side normal GUI headless fixture | NotRun | `audiolens-gui-consumer-side` / `synvelis-gui-consumer-side` は fixture 未実装で `not_run` | AL #127、SV #176/#177。fixture 実装後に extra tasks/専用 lane を接続して再 dispatch |
| per-case expected/observed ingest | NotRun | OBS oracle rows の `expected` / `observed` / `fixture_version` は null または未接続。aggregate は値を捏造していない | consumer-verify workflow + evidence.mjs。consumer emitter は AL #127 / SV #28。machine-readable ingest 後に同 tupleで再検証 |
| formal acceptance overall | NotRun | Required の Windows GUI-L2/EXT-L3、Windows/macOS OS-L1、ruviform exact 3OS CI、consumer exact Full CI、per-case ingest が残る。Fail は観測されなかったが、NotRun/Unsupported を Pass にできない | RF #281 gate owner。本 ledger の gap owner ごとの再検証後、同じまたは更新された fixed tupleで formal acceptanceを再評価 |

## 5. RF #628〜#631 harness 接続状況

| harness | 状態 | exact tuple での意味 | gap / owner |
| --- | --- | --- | --- |
| RF #628 deterministic runtime | CLOSED。consumer canonical oracle へ接続済み | AL/SV の rf628 oracle が passし、fixture version が candidate SHA付きで記録された | OS-L1 deterministic supporting evidence。Windows L2/L3や endpoint/pass の代替ではない |
| RF #629 virtual OS endpoint | CLOSED。manual lane `test-os-endpoint-wiring` 等は存在 | exact tuple artifact に endpoint case はなく、consumer製品 acceptance の evidence はない | provisioned Windows endpoint runner で SV 側 acceptance を実施。AL は非提供機能なら NotApplicable を維持 |
| RF #630 ABI test plugin | CLOSED。fixture/validator/real dock harnessは存在 | SV の native dock row は capability-absent `unsupported` で、exact tuple の製品受入 evidence はない | SV #176/#177 + RF #630。interactive Windows real ABI/native dock lane |
| RF #631 real-window runner | CLOSED。runnerと evidence schema は存在 | AL/SV の real-window row は capability-absent `unsupported` で、exact tuple の製品 GUI evidence はない | AL #127、SV #176/#177 + RF #631。interactive Windows exact tuple lane |

## 6. Owner lane の現況

| owner | issue state | この tuple で確認できたこと | 残件 |
| --- | --- | --- | --- |
| AL #127 | OPEN | exact SHA resolve、Ubuntu OS-L1 lanes、OBS logging/non-interference、rf628 oracle、UI headless boundary/semantic pass | exact Full CI、Windows/macOS L1、consumer-side GUI fixture、Windows real GUI L2、per-case ingest |
| SV #28 | OPEN | exact SHA resolve、Ubuntu OS-L1 lanes、OBS logging/non-interference、rf628 oracle/RT alloc、UI headless boundary/semantic pass | exact Full CI、Windows/macOS L1、Windows GUI-L2/EXT-L3、virtual endpoint、plugin/native dock、per-case ingest |
| SV #176/#177 | OPEN | aggregate owner routing が GUI/native dock gap をこの laneへ振り分けた | consumer-side GUI fixture、real-window acceptance、native dock acceptance |
| RF #628〜#631 | CLOSED | harness mechanism は main candidate に存在し、#628 は exact tuple oracle へ接続済み | closed issue を現行 owner に戻さず、consumer product ownerと workflow mechanism で再検証する |

## 7. Aggregate case ledger（verdict は aggregate の値をそのまま転記）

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

## 8. 結論

formal acceptance は **NotRun** である。観測された case failure はなく、固定 tuple の Ubuntu headless cross-consumer evidence と aggregate/owner routing は成功した。しかし Required の Windows GUI-L2/EXT-L3、Windows/macOS OS-L1、ruviform exact 3OS CI、consumer exact Full CI、per-case expected/observed ingest が未実走である。したがって PR は `Refs #281` に留め、`Closes #281` の根拠にはしない。
