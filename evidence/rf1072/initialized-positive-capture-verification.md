# rf#1072 Initialized positive real ABI capture — verification evidence

Date: 2026-12-01  
OS: Microsoft Windows 10.0.26300.9974（Git Bash/MSYS shell、x86_64）  
Branch: `test/1072-initialized-positive-capture`  
Verification target: `67895b6ccf3a2000af0bae0daac47c92c368a7f9`（作業開始時およびevidence作成時の最新 `origin/main`。PR #1083、#1088、#1091、#1099、#1102、#1103、#1104を含む）+ 本 slice の working tree diff。base advanceは発生しなかった。  
Scope: Issue rf#1072 partial Initialized positive real ABI capture leg slice。VST3/CLAP両ABIのreal ABI stateful L1 E2Eで、Activateへ進まない `Initialized` boundaryのpositive coordinated captureを実測し、docs/test-spec/impl IR/evidenceを同期する。production adapter/host/core/wire/runner/fixture source、consumer採用、rf#1071 offline残件、capability matrix、docs index最終統合は対象外。これは local validation であり、merge後CIを統合検証証拠として代替しない。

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
| `mise run test-l1-real-plugin` | 0 | Pass | real ABI canonical lane。stateful suiteはCLAP 12/12、VST3 14/14がPass。両ABIの `real_stateful_test_plugin_l1_initialized_coordinated_capture_positive`、既存 `real_stateful_test_plugin_l1_created_capture_begin_unsupported`、`real_stateful_test_plugin_l1_capture_expires_after_real_ttl`、`real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed`、coordinated capture matrixがPass。rf#1071 offline harness testsも同lane内でPassしたが、このsliceではrf#1071を編集していない。 |

`*-full`、Feature Matrix、MSRV、3OS横断は日常ローカル検証では NotRun とし、branch CI / merge後CI / Daily CIに委譲する。手動CI dispatchはこのsliceの受入条件に含まれず、実施しなかった。CI watchも実施していない。

補助証拠（canonical = mise）: 初期のlint反復では、新規rustdoc内の識別子backtick不足を `mise run lint-l1-real-plugin` が検出した。修正後に上記10本のcanonical laneを最初から実行し直し、全てexit 0だった。直接 `cargo test` による対象testの事前確認も両ABIでPassしたが、これは補助的な事前確認であり、本書のPass根拠はcanonical laneである。

## Initialized positive evidence（両 ABI）

| evidence | VST3 | CLAP |
| --- | --- | --- |
| test | `crates/ruviform-plugin-test-vst3/tests/l1_stateful_test_plugin_e2e.rs` の `real_stateful_test_plugin_l1_initialized_coordinated_capture_positive` | `crates/ruviform-plugin-test-clap/tests/l1_stateful_test_plugin_e2e.rs` の同名test |
| execution | Pass（stateful suite 14/14内） | Pass（stateful suite 12/12内） |
| instance order | instantiate → `Initialize` → lifecycle確認 → `SaveState` oracle → `BeginStateCapture` → agreed `CaptureState` → `Destroy` | 同左 |
| lifecycle boundary | `host.lifecycle_state(handle) == Some(LifecycleState::Initialized)` を確認した。Activate/StartProcessingへ進んでいない。 | 同左。 |
| state oracle | capture前に `HostCommand::SaveState` が同一stateのbytesを返した。 | 同左。bytesはCLAP single-stream state oracle。 |
| agreement begin | `HostCommand::BeginStateCapture` が `Ok(HostReply::StateCaptureAgreement { context })` を返し、`context.boundary() == LifecycleState::Initialized` だった。 | 同左。 |
| positive capture | `CaptureState { mode: StateCaptureMode::Agreed { token } }` が `Ok(HostReply::CapturedState { outcome })` を返した。 | 同左。 |
| provenance | `outcome.provenance` はtoken一致の `StateCaptureProvenance::VerifiedAgreement { token, lifecycle: LifecycleState::Initialized }` だった。 | 同左。 |
| byte equivalence | `outcome.bytes` は同一stateの `SaveState` oracleとbyte-identicalだった。byte equalityはequivalence checkであり、provenance昇格の根拠はtoken一致の `VerifiedAgreement` である。 | 同左。 |
| teardown | token consumeの追加negative chainは既存matrixへ委ね、`Destroy` まで進んだ。child instanceを後続testへ残さない。 | 同左。 |

## Existing matrix preservation

`mise run test-l1-real-plugin` では、新規legだけでなく既存のreal ABI matrixもPassした。少なくとも次の区別を維持している。

| case | result | observation |
| --- | --- | --- |
| Activated positive exact-echo capture | Pass | `real_stateful_test_plugin_l1_coordinated_capture_matrix` のpositive legが `VerifiedAgreement`、token一致、bytes==同一state `SaveState` oracleを確認。 |
| consumed token reuse | Pass | `Err(HostError::InvalidValue)`。 |
| stable non-processing ad-hoc | Pass | `HostStableBoundary`でありverifiedへ昇格しない。 |
| restore後 stale token | Pass | `InvalidValue`。 |
| nonce/generation/expiry-field mismatch | Pass | token field mutationによるunknown tokenとして `InvalidValue`。real-time expiry legとは別。 |
| processing boundary | Pass | pre-processing token stale、processing中begin fail-closed、processing中ad-hocは `Unverified`。 |
| capture seam無し plugin | Pass | `test_fault`/`test_gain`で `BeginStateCapture = Unsupported`。 |
| save failure | Pass | permission-denied fault surfaceでcapture error、positive provenanceなし。 |
| echo-mismatch fixture leg | Pass | 成功echo mismatchが `PluginFailed`、bytes/provenance非返却、同token retryが `InvalidValue`。 |
| expiry realtime leg | Pass | fake clock/mock time/test-only time injectionなしに30,000 ms + 500 ms経過後、同一tokenが `InvalidValue`。 |
| Created negative contract leg | Pass | `BeginStateCapture = Unsupported`、agreement context/tokenなし、init前ad-hoc captureは `PluginFailed`。 |
| scope mismatch typed leg | NotRun（構造的に構成不可能） | `StateCaptureScope`は `InstanceState` 単一variant。unknown wire discriminantのfail-closedはadapter契約で扱う。 |

## Evidence scope

Initialized positive evidenceのscopeは、ruviform `test_stateful` fixtureの明示的opt-in seamと、out-of-process real ABI L1 laneに限定される。`Created` positiveは設計上 `NotApplicable` であり、このevidenceをCreated、標準state verbのみのplugin、市販plugin一般、consumerの `Coordinated` quality昇格へ転用しない。L0 in-process fake-plugin evidenceとproduction reference runner evidenceとはlayerとobject lifetimeが異なるため、相互に一般化しない。

## Non-evidence（この evidence が主張しないもの）

- Issue rf#1072全体、AC8全項目、またはIssue closeの完了。PR本文は `Refs #1072` とし、close系keywordを使わない。
- `Created` positive coordinated captureのreal ABI実測。設計上のpositive scope外であり、positive evidenceの欠落として扱わない。
- consumer repository（Synvelis/AudioLens）pin/code更新、`StateCaptureQuality`採用、project state store/recipe wiring、compat tracking。hard relation rf#1072 → sv#128はdownstream consumer採用にscopedされ、このsliceでは残件である。
- fixture/adapter/host実装を伴う broader capability/evidence expansion、およびconsumerが利用するL1 evidenceの拡張。Initialized positive後にIssue close必須かどうかを再評価する残件である。
- rf#1071 offline render側の独立残件。canonical lane内で既存offline harnessはPassしたが、このsliceではその実装・文書・evidenceを編集していない。
- production adapter/host/core/wire/runner/fixture source、bridge capability matrix、wire schema/version、root `Cargo.toml`、`Cargo.lock`、`mise.toml`、CI設定の変更。これらは本sliceでは未変更。
- GUI/Native Editor、AU、物理機材、市販plugin互換性。
- `*-full`、Feature Matrix、MSRV、3OS横断。NotRunであり、branch CI / merge後CI / Daily CIに委譲。
- docs index（`docs/**/README.md`）同期。Coordinatorが統合時に整備するため未編集。
- merge後 main SHAに対する必須CI。統合検証はmerge後CI証拠であり、本書のlocal Passはその代替ではない。

## Artifact / infrastructure note

- 全real ABI testは `#[ignore]`-gatedであり、`mise run test-l1-real-plugin` がfixture cdylibとrunner binaryをbuildしてから `--ignored` を選択する。artifact不在をskipにしない既存契約を維持した。
- 最終canonical実行ではrunner artifact不足、spawn timeout、environment failureは発生しなかった。
- `Cargo.lock`とroot `Cargo.toml`は変更していない。
