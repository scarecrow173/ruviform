# rf#1072 real ABI coordinated state capture — echo-mismatch verification evidence

Date: 2026-11-30
OS: Microsoft Windows 10.0.26300.9974（Git Bash/MSYS shell、x86_64）
Branch: `feature/1072-echo-mismatch-leg`
Verification target: `c6cee58f516e285abdc043413eb0516a6132c3eb`（作業開始時の最新 `origin/main`、PR `scarecrow173/ruviform#1087` と `scarecrow173/ruviform#1088` を含む）+ 本 slice の working tree diff。base advanceは発生しなかった。
Scope: Issue rf#1072 partial echo-mismatch slice。AC8残件のうち real ABI echo-mismatch専用fixture legだけを対象とし、Issue全体やAC8全項目の完了を意味しない。これは local validation であり、merge後CIを統合検証証拠として代替しない。

## Canonical verification lanes（canonical = mise）

| command | exit | result | notes |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | Windows長パス `os error 206` は発生しなかった。clean same-HEAD short-path worktreeでの再実走は不要だった。 |
| `mise run check ruviform-plugin-test-vst3` | 0 | Pass | 変更crateの通常feature compile。 |
| `mise run lint ruviform-plugin-test-vst3` | 0 | Pass | `-D warnings` lane。 |
| `mise run test ruviform-plugin-test-vst3` | 0 | Pass | 通常test lane。real ABI ignored testsはここでは実行されない。 |
| `mise run check ruviform-plugin-test-clap` | 0 | Pass | 変更crateの通常feature compile。 |
| `mise run lint ruviform-plugin-test-clap` | 0 | Pass | `-D warnings` lane。 |
| `mise run test ruviform-plugin-test-clap` | 0 | Pass | 通常test lane。real ABI ignored testsはここでは実行されない。 |
| `mise run check-l1-real-plugin` | 0 | Pass | adapter + fixture + runner + E2E targetを `l1-runner` featureでcompile。 |
| `mise run lint-l1-real-plugin` | 0 | Pass | adapter + fixture + runner + E2E targetを `-D warnings` でlint。 |
| `mise run test-l1-real-plugin` | 0 | Pass | real ABI canonical lane。VST3 stateful suite 10/10、CLAP stateful suite 12/12を含む。両 ABI の `real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed` と既存 `real_stateful_test_plugin_l1_capture_expires_after_real_ttl` がPass。rf#1071 offline harness testsも同lane内でPass（このsliceでは編集していない）。 |

`*-full`、Feature Matrix、MSRV、3OS横断は日常ローカル検証では NotRun とし、branch CI / merge後CI / Daily CIに委譲する。手動CI dispatchはこのsliceの受入条件に含まれず、実施しなかった。

補助証拠（canonical = mise）: `mise exec -- prek run --all-files` は exit 0 / Pass。trailing whitespace、end-of-file、YAML/TOML、mixed line ending、UTF-8 BOM、private key、actionlint（changed workflowsなし）を確認した。

## Echo-mismatch evidence（両 ABI）

| evidence | VST3 | CLAP |
| --- | --- | --- |
| test | `crates/ruviform-plugin-test-vst3/tests/l1_stateful_test_plugin_e2e.rs` の `real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed` | `crates/ruviform-plugin-test-clap/tests/l1_stateful_test_plugin_e2e.rs` の同名test |
| execution | Pass（stateful suite 10/10内） | Pass（stateful suite 12/12内） |
| positive control | 同一test内で、arm前のdefault `test_stateful`に対し `BeginStateCapture` → `CaptureState { mode: Agreed }` が `StateCaptureProvenance::VerifiedAgreement { token, lifecycle: Activated }` を返し、bytesが同一stateの `SaveState` oracleと一致することを確認した。 | 同左。bytesはCLAP single-stream state oracleと一致。 |
| fixture-only control方式 | dedicated class/descriptorは追加せず、fixture-private sentinel gain `f64::MIN_POSITIVE`を通常の `RestoreState`でrestoreしたinstanceだけがwrong echoをarmする。VST3ではwrapperがcomponent-state streamをinspectして巻き戻し、通常`setState`へdelegateする。制御はinstance-scopedで、環境変数・process-wide static・descriptor名判定を使わない。 | 同じsentinel gainを`clap.ext.state` `load`後のmirror値で判定し、そのinstanceのshared stateにだけ保持する。制御はinstance-scopedで、環境変数・process-wide static・descriptor名判定を使わない。 |
| shifted field | 正しいpresented tokenをacknowledgeし、presented tokenと acknowledgementの一致確認までexact-echoと同じ規則を通したうえで、成功echoの`nonce`だけを`wrapping_add(1)`ずらす。`generation`/`scope`/`expires_at_ticks`は入力値をechoする。 | 同左。 |
| fail-closed result | wrong-echo legではfresh tokenを使い、`CaptureState { mode: Agreed }`が`Err(HostError::PluginFailed)`。`Ok(HostReply::CapturedState)`ではないためcapture bytesと`StateCaptureProvenance::VerifiedAgreement`は返らない。 | 同左。 |
| consumed-token retry | 同じtokenのretryは`Err(HostError::InvalidValue)`であり、wrong-echo失敗後もtokenがconsume済みであることを確認した。 | 同左。 |
| distinction | unknown/stale token、token field mutation、expiry、seam呼び出し失敗、save failure、crash/timeoutではなく、pluginが成功statusを返すecho mismatch経路である。echo seam内部のcall traceは外部error surfaceから直接観測していないが、fixture実装はdeterministicに成功echoの`nonce`だけをずらし、host-visible結果を上記のとおりassertした。 | 同左。 |

## Expiry realtime evidence（両 ABI）

| evidence | VST3 | CLAP |
| --- | --- | --- |
| test | `crates/ruviform-plugin-test-vst3/tests/l1_stateful_test_plugin_e2e.rs` の `real_stateful_test_plugin_l1_capture_expires_after_real_ttl` | `crates/ruviform-plugin-test-clap/tests/l1_stateful_test_plugin_e2e.rs` の同名test |
| execution | Pass（stateful suite 10/10内） | Pass（stateful suite 12/12内） |
| immediate control | 専用tokenで `BeginStateCapture` → `CaptureState { mode: Agreed }` が `StateCaptureProvenance::VerifiedAgreement { token, lifecycle: Activated }` を返し、token echo一致を確認。bytesは同一stateの `SaveState` oracleと一致したが、このbyte一致はexpiry判定へ昇格していない。 | VST3と同じ意味のcontrolがPass。bytesはCLAP single-stream state oracleと一致。 |
| real-time wait | control tokenをconsumeした後、expiry用に新しいtokenをbeginし、issuer-local TTL `STATE_CAPTURE_TOKEN_TTL_MS = 30000` に明示margin 500 msを足した 30,500 ms を `std::thread::sleep` で実時間待機。`std::time::Instant` で経過を測り、少なくとも30,000 ms経過していることをassertした。 | 同左。 |
| time source | fake clock、mock time、issuer内部時計の操作、test-only time injection、token field mutationは使用していない。`expires_at_ticks`をwall-clock deadlineとして解釈していない。 | 同左。 |
| invalidation cause exclusion | 待機中にlifecycle transition、processing開始/停止、restore、state mutation、instance destroy/rebind、新しい`BeginStateCapture`によるsupersede、token mismatch提示を行っていない。 | 同左。 |
| fail-closed result | TTL経過後、同一tokenの`CaptureState { mode: Agreed }` は `Err(HostError::InvalidValue)`。`HostReply::CapturedState`、capture bytes、`StateCaptureProvenance::VerifiedAgreement`を返さず、後続のbyte captureやrestore成功をexpiry evidenceへ昇格しない。 | 同左。 |

現行public error型はexpiry専用variantを持たないため、`InvalidValue`単独をexpiry専用errorとは扱っていない。expiry evidenceは、即時control成功、同一token、無関係なinvalidation排除、実時間30,000 ms+margin経過の組合せである。plugin seam内部でどの時点まで呼ばれたかの直接証拠はこの外部観測testでは取得していないが、host-visible surfaceではcapture成功へ進まないことを確認した。

## Existing matrix preservation

`real_stateful_test_plugin_l1_coordinated_capture_matrix` は両ABIで変更せずPassした。少なくとも次のlegを維持している。

| case | result | observation |
| --- | --- | --- |
| positive exact-echo capture | Pass | `VerifiedAgreement`、token一致、bytes==同一state `SaveState` oracle。 |
| consumed token reuse | Pass | `Err(HostError::InvalidValue)`。 |
| stable non-processing ad-hoc | Pass | `HostStableBoundary`でありverifiedへ昇格しない。 |
| restore後 stale token | Pass | `InvalidValue`。 |
| nonce mismatch | Pass | token field mutationによるunknown tokenとして`InvalidValue`。 |
| generation mismatch | Pass | 同上。 |
| expiry field mismatch | Pass | `expires_at_ticks()+1`のfield mutation tokenは`InvalidValue`。real-time expiry legとは別legであり、削除・緩和していない。 |
| lifecycle invalidation / processing begin / processing ad-hoc | Pass | pre-processing token stale、processing中begin fail-closed、processing中ad-hocは`Unverified`。 |
| capture seam無し plugin | Pass | `test_fault`/`test_gain`で`BeginStateCapture = Unsupported`。 |
| save failure | Pass | permission-denied fault surfaceでcapture error、positive provenanceなし。 |
| echo-mismatch専用fixture leg | Pass | 両ABIの`real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed`で、成功echo mismatchが`PluginFailed`、bytes/provenance非返却、同token retryが`InvalidValue`であることを確認。 |
| Created boundary positive | NotRun / out of scope | VST3/CLAP adapterはABI objectが`init`まで存在しない。Created対応は別設計判断。 |
| scope mismatch typed leg | NotRun（構造的に構成不可能） | `StateCaptureScope`は`InstanceState`単一variant。wire unknown discriminantのfail-closedはadapter契約で扱う。 |

## Capability matrix 根拠

このsliceではbridge capability matrixを変更していない。既存の`state_save_restore`と`coordinated_state_capture`の分離、およびfixture-private seam限定のscoped `Verified`判断を弱めていない。今回のecho-mismatch evidenceは成功echo mismatchのfail-closedを、既存expiry evidenceはtoken失効のfail-closedを示すものであり、標準state verbのみのpluginや市販plugin一般のcapability昇格根拠ではない。

## Non-evidence（この evidence が主張しないもの）

- Issue rf#1072全体またはAC8全項目の完了。
- Created boundaryにおけるVST3/CLAP real ABI capture対応。
- consumer repository（Synvelis/AudioLens）のpin/code更新、`StateCaptureQuality`採用、project state store/recipe wiring。
- rf#1071 offline render側の変更。canonical lane内で既存offline harnessはPassしたが、このsliceではその実装・文書・evidenceを編集していない。
- 市販plugin一般や標準state verbのみのpluginをcoordinated対応と推測するheuristic。
- GUI/Native Editor、AU、物理機材。
- wire schema/version、core API、HostCommand/HostReply、runner、production adapter、capability matrixの変更。これらは本sliceでは未変更。fixture sourceとlease済みtest/docs/evidenceだけを変更した。
- `*-full`、Feature Matrix、MSRV、3OS横断。NotRunであり、branch CI / merge後CI / Daily CIに委譲。
- docs index（`docs/**/README.md`）同期。Coordinatorが統合時に整備するため未編集。

## Artifact / infrastructure note

- 全real ABI testは`#[ignore]`-gatedであり、`mise run test-l1-real-plugin`がfixture cdylibとrunner binaryをbuildしてから`--ignored`を選択する。artifact不在をskipにしない既存契約を維持した。
- 今回の実行ではrunner artifact不足、spawn timeout、infrastructure failureは発生しなかった。
- `Cargo.lock`とroot `Cargo.toml`は変更していない。
