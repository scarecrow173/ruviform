# rf#1072 Created negative contract leg — verification evidence

Date: 2026-11-30  
OS: Microsoft Windows 10.0.26300.9974（Git Bash/MSYS shell、x86_64）  
Branch: `test/1072-created-negative-contract`  
Verification target: `f4d1334ef22af7b9781b27166c763512e8b1f44c`（作業開始時の最新 `origin/main`。PR #1099 Created boundary contract designを含む）+ 本 slice の working tree diff。base advanceは発生しなかった。  
Scope: Issue rf#1072 partial Created negative contract leg slice。VST3/CLAP両ABIのreal ABI stateful L1 E2EでCreated boundaryのnegative contractを実測し、docs/test-spec/impl IR/evidenceを同期する。production adapter/host/core/wire/runner/fixture source、Initialized positive evidence拡張、consumer採用、rf#1071 offline残件、docs index最終統合は対象外。これは local validation であり、merge後CIを統合検証証拠として代替しない。

## Canonical verification lanes（canonical = mise）

| command | exit | result | notes |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | workspace format check。 |
| `mise run check ruviform-plugin-test-vst3` | 0 | Pass | 変更crateの通常feature compile。 |
| `mise run lint ruviform-plugin-test-vst3` | 0 | Pass | `-D warnings` lane。 |
| `mise run test ruviform-plugin-test-vst3` | 0 | Pass | 通常test lane。real ABI ignored testsはここでは実行されない。 |
| `mise run check ruviform-plugin-test-clap` | 0 | Pass | 変更crateの通常feature compile。 |
| `mise run lint ruviform-plugin-test-clap` | 0 | Pass | `-D warnings` lane。 |
| `mise run test ruviform-plugin-test-clap` | 0 | Pass | 通常test lane。real ABI ignored testsはここでは実行されない。 |
| `mise run check-l1-real-plugin` | 0 | Pass | adapter + fixture + runner + E2E targetを `l1-runner` featureでcompile。 |
| `mise run lint-l1-real-plugin` | 0 | Pass | adapter + fixture + runner + E2E targetを `-D warnings` でlint。 |
| `mise run test-l1-real-plugin` | 0 | Pass | real ABI canonical lane。stateful suiteはCLAP 11/11、VST3 13/13がPass。両ABIの `real_stateful_test_plugin_l1_created_capture_begin_unsupported`、既存 `real_stateful_test_plugin_l1_capture_expires_after_real_ttl`、`real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed`、coordinated capture matrixがPass。rf#1071 offline harness testsも同lane内でPassしたが、このsliceではrf#1071を編集していない。 |

`*-full`、Feature Matrix、MSRV、3OS横断は日常ローカル検証では NotRun とし、branch CI / merge後CI / Daily CIに委譲する。手動CI dispatchはこのsliceの受入条件に含まれず、実施しなかった。CI watchも実施していない。

補助証拠（canonical = mise）: `mise exec -- prek run --all-files` は exit 0 / Pass。trailing whitespace、end-of-file、YAML/TOML、mixed line ending、UTF-8 BOM、private key、actionlint（changed workflowsなし）を確認した。

## Created negative contract evidence（両 ABI）

| evidence | VST3 | CLAP |
| --- | --- | --- |
| test | `crates/ruviform-plugin-test-vst3/tests/l1_stateful_test_plugin_e2e.rs` の `real_stateful_test_plugin_l1_created_capture_begin_unsupported` | `crates/ruviform-plugin-test-clap/tests/l1_stateful_test_plugin_e2e.rs` の同名test |
| execution | Pass（stateful suite 13/13内） | Pass（stateful suite 11/11内） |
| instance order | instantiate → Created begin negative → Created ad-hoc capture negative → Initialize → post-init begin control → Destroy | 同左 |
| Created lifecycle確認 | `host.lifecycle_state(handle) == Some(LifecycleState::Created)` を確認した。 | 同左。 |
| Created `BeginStateCapture` | `Err(HostError::Unsupported)`。`InvalidValue`、`PluginFailed`、`Ok(HostReply::StateCaptureAgreement)` ではない。`Err` であるため agreement context/tokenは返らない。 | 同左。 |
| Created `CaptureState { mode: AdHoc }` | `Err(HostError::PluginFailed)`。init前のstandard state verb surfaceがないfailure classであり、capability unsupportedとは区別する。`Ok(HostReply::CapturedState)` ではないため capture bytes、`HostStableBoundary`、`VerifiedAgreement` provenanceは返らない。 | 同左。 |
| post-init begin対照 | `Initialize` 後の `BeginStateCapture` は `Ok(HostReply::StateCaptureAgreement { context })` で、`context.boundary() == LifecycleState::Initialized`。beginのみの対照であり、capture bytes、`SaveState` oracle、provenanceを伴うInitialized positive capture evidenceではない。 | 同左。 |
| teardown | tokenをcaptureへ使わず `Destroy` まで進み、testはPassした。child instanceを後続testへ残す構成ではない。 | 同左。 |

## token非発行の解釈

black-box testが直接観測できるのは、`Created` の `BeginStateCapture` が `Err(HostError::Unsupported)` であり、`StateCaptureAgreement` reply、context、tokenがcallerへ返らないことである。issuer内部のcounterやpending tableは外部surfaceから観測していない。

この観測を、host/runner側のcapability-first implementation contractと照合してtoken非発行と記録する。現行host/runnerは agreement capabilityが `Declared` の場合だけissuerへ進みcandidate tokenをmintし、`Declared` でなければtoken mint前に `Unsupported` を返す。現行 VST3/CLAP adapterはinit前にABI objectを持たず、`Created` ではcapture seamとstandard state verbへ到達できない。したがって、このnegative legではcapability queryが `Declared` へ進まず、host-visibleなagreement context/tokenは発行されない。opaque tokenのgeneration/nonce初期値へ依存するassertionは追加していない。

## 既存matrixの保持

`mise run test-l1-real-plugin` はexit 0であり、次の既存evidenceを削除・緩和・skipせずにPassした。

| case | result | observation |
| --- | --- | --- |
| positive exact-echo capture | Pass | `VerifiedAgreement`、token一致、bytes==同一state `SaveState` oracle。引き続き `Activated` scopeのevidenceであり、Createdを証明しない。 |
| consumed token reuse | Pass | `Err(HostError::InvalidValue)`。 |
| stable non-processing ad-hoc | Pass | `HostStableBoundary`でありverifiedへ昇格しない。 |
| restore後 stale token | Pass | `InvalidValue`。 |
| nonce/generation/expiry-field mismatch | Pass | token field mutationによるunknown tokenとして `InvalidValue`。 |
| lifecycle invalidation / processing begin / processing ad-hoc | Pass | pre-processing token stale、processing中begin fail-closed、processing中ad-hocは `Unverified`。 |
| capture seam無し plugin | Pass | `test_fault`/`test_gain`で `BeginStateCapture = Unsupported`。 |
| save failure | Pass | permission-denied fault surfaceでcapture error、positive provenanceなし。 |
| echo-mismatch専用fixture leg | Pass | 成功echo mismatchが `PluginFailed`、bytes/provenance非返却、同token retryが `InvalidValue`。 |
| expiry realtime leg | Pass | 30,000 ms + 500 ms marginの実時間経過後、同一tokenが `InvalidValue` でfail-closed。 |
| byte==`SaveState` oracle | Pass | positive exact-echo controlで維持。RFST v2 blob layoutやfixture formatは変更していない。 |
| bridge capability matrix scoped `Verified` | unchanged | 本sliceではmatrixを変更していない。fixture-private seam限定の解釈を弱めていない。 |

## Created boundary status

| cell/lane | status | honest interpretation |
| --- | --- | --- |
| real ABI VST3/CLAP `Created` positive coordinated capture | NotApplicable by design | positive capture scope外。未実行の `NotRun` ではなく、Initialized/Activated evidenceから推論してはいけないcell。 |
| real ABI VST3/CLAP `Created` agreement begin negative contract leg | Pass | `BeginStateCapture = Unsupported`、agreement context/token非返却を両ABIで実測。 |
| real ABI VST3/CLAP `Created` ad-hoc byte capture negative leg | Pass | init前byte captureは `PluginFailed`、bytes/provenance非返却を両ABIで実測。 |
| real ABI VST3/CLAP `Initialized` positive capture | contract-eligible / real ABI measured evidenceなし | 本sliceのpost-init begin対照はInitialized positive capture evidenceではない。 |
| real ABI VST3/CLAP `Activated` positive capture | existing scoped evidence | 既存positive matrixが観測するlifecycle scope。Createdを証明しない。 |
| production reference runner `Initialized` positive pass-through | existing scoped evidence | capable mock `GainPlugin`とproduction runner mechanismのscope。real ABI adapter/fixture evidenceではない。 |
| L0 fake-plugin `Created` positive verified agreement | existing scoped evidence | in-process Rust objectが `Created` から存在するcontrolled fixtureのscope。VST3/CLAP real ABIへ転用しない。 |

## Non-evidence（この evidence が主張しないもの）

- Issue rf#1072全体、AC8全項目、またはIssue closeの完了。PR本文は `Refs #1072` とし、close系keywordを使わない。
- `Created` positive coordinated captureのreal ABI実測。設計上のpositive scope外であり、positive evidenceの欠落として扱わない。
- Initialized positive real ABI capture leg。capture bytes、`VerifiedAgreement` provenance、byte==`SaveState` oracleを伴う完全なpositive evidenceは後続。
- fixture/adapter/host実装を伴うcapability/evidence拡張、consumerが利用するL1 evidenceの拡張。
- consumer repository（Synvelis/AudioLens）pin/code更新、`StateCaptureQuality`採用、project state store/recipe wiring。
- rf#1071 offline render側の独立残件。canonical lane内で既存offline harnessはPassしたが、このsliceではその実装・文書・evidenceを編集していない。
- production adapter/host/core/wire/runner/fixture source、bridge capability matrix、wire schema/version、root `Cargo.toml`、`Cargo.lock`、`mise.toml`、CI設定の変更。これらは本sliceでは未変更。
- 市販plugin一般や標準state verbのみのpluginをcoordinated対応と推測するheuristic。
- `*-full`、Feature Matrix、MSRV、3OS横断。NotRunであり、branch CI / merge後CI / Daily CIに委譲。
- docs index（`docs/**/README.md`）同期。Coordinatorが統合時に整備するため未編集。
- merge後 main SHAに対する必須CI。統合検証はmerge後CI証拠であり、本書のlocal Passはその代替ではない。

## Artifact / infrastructure note

- 全real ABI testは `#[ignore]`-gatedであり、`mise run test-l1-real-plugin` がfixture cdylibとrunner binaryをbuildしてから `--ignored` を選択する。artifact不在をskipにしない既存契約を維持した。
- 今回の実行ではrunner artifact不足、spawn timeout、environment failureは発生しなかった。
- `Cargo.lock`とroot `Cargo.toml`は変更していない。
