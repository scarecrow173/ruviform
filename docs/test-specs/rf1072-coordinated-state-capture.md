---
id: "TSPEC-rf1072coordinatedcapture"
type: "test-spec"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation test spec"
created: "2026-11-29"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "docs/specs/rf1072-coordinated-state-capture.md"
    - "docs/designs/rf1072-coordinated-state-capture.md"
  verifies:
    - "docs/specs/rf1072-coordinated-state-capture.md"
    - "docs/designs/rf1072-coordinated-state-capture.md"
---

# rf#1072 — coordinated state capture agreement foundation test spec

## canonical lanes

- `mise run test ruviform-plugin-core`
- `mise run test ruviform-plugin-host`
- `mise run test ruviform-audio-plugin-bridge`
- downstream nonbreakage: `mise run check/lint/test ruviform-plugin-export`, `check/test ruviform-plugin-vst3`, `check/test ruviform-plugin-clap`

## required test matrix

| case | expected | implementation |
| --- | --- | --- |
| token begin at stable boundary + exact echo capture | Pass, `VerifiedAgreement` | host fixture tests |
| consumed token reuse | Pass, `InvalidValue` | core issuer/L0/L1 tests |
| mismatched or unknown token | Pass, `InvalidValue` | core issuer/L0 tests |
| restore after begin | Pass, prior token stale | L0/L1 tests |
| processing boundary | Pass, agreement begin/capture fail closed | core/L0 tests |
| default byte-only plugin | Pass, `Unsupported`, no implicit coordination | L0 fixture tests |
| ad-hoc stable capture | Pass, `HostStableBoundary`, not verified | L0/L1 tests |
| ad-hoc processing capture | Pass if bytes succeed but `Unverified` | provenance rule/unit coverage |
| wire v11 command/reply roundtrip | Pass | wire tests |
| unknown capture scope/mode/provenance discriminant | Pass, decode `Malformed` | wire tests |
| L1 test-worker propagation | Pass, metadata lossless | `l1_proxy_e2e` composite test |
| production runner mechanism bit and positive pass-through | Pass, exact echo/bytes/provenance | `l1_runner_e2e` direct wire tests and composite runner test |
| bridge matrix separation | Pass, independent dimension | cap unit and bridge e2e tests |
| real ABI VST3/CLAP fixture positive at Initialized | Pass, exact echo + `VerifiedAgreement` lifecycle `Initialized` + bytes equal `SaveState` | `real_stateful_test_plugin_l1_initialized_coordinated_capture_positive` in both stateful L1 tests |
| real ABI VST3/CLAP fixture positive at Activated | Pass, exact echo + `VerifiedAgreement` lifecycle `Activated` + bytes equal `SaveState` | positive leg of `real_stateful_test_plugin_l1_coordinated_capture_matrix` in both stateful L1 tests |
| real ABI ad-hoc stable capture | Pass, `HostStableBoundary`, not verified | both stateful L1 tests |
| real ABI processing capture | Pass, agreement fail-closed; AdHoc success is `Unverified` | both stateful L1 tests |
| real ABI reused/stale/mismatched token | Pass, `InvalidValue` | both stateful L1 tests |
| real ABI standard state verbs, no capture seam | Pass, `BeginStateCapture = Unsupported`, no token | `test_fault` fixture legs |
| real ABI no usable state extension, no capture seam | Pass, `BeginStateCapture = Unsupported`, no token | `test_gain` fixture legs |
| real ABI save failure | Pass, capture error and no positive provenance | permission-denied fault surface where runnable |
| real ABI echo-mismatch fixture leg | Pass, `PluginFailed`, no bytes/provenance, same-token retry `InvalidValue` | `real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed` in both stateful L1 tests |
| expiry realtime wait leg | Pass, unchanged token fails closed with `InvalidValue` after real 30,000 ms + 500 ms margin | `real_stateful_test_plugin_l1_capture_expires_after_real_ttl` in both stateful L1 tests |
| real ABI Created positive capture | NotApplicable by design, never claimed from Initialized/Activated evidence | contract matrix only; no positive test is required or permitted to claim this cell |
| real ABI Created agreement begin | Pass as negative: defined `Unsupported`, no agreement context/token returned, distinct from post-init `Declared` | `real_stateful_test_plugin_l1_created_capture_begin_unsupported` in both stateful L1 tests |
| real ABI Created ad-hoc byte capture | Pass as negative: pre-init byte capture is `PluginFailed`, with no `CapturedState` bytes/provenance | `real_stateful_test_plugin_l1_created_capture_begin_unsupported` in both stateful L1 tests |

## Created boundary matrix rule

`Created` は中立lifecycle上の stable non-processing boundaryだが、現行 VST3/CLAP real ABI positive scopeは `Initialized`/`Activated` に限定する。L0 in-process fake pluginでは `Created` positive verified agreementを構成できるが、object lifetimeの違うreal ABIへ転用しない。現行 VST3/CLAP adapterは `init` までABI objectを作らず、`Created` ではstate verbとcapture seamへ到達できない。

このため、positive matrixでは `Created` を `NotApplicable` とし、negative matrixでは `BeginStateCapture` のdefined `Unsupported` とtoken非発行をpositive evidenceと分ける。両stateful L1 testの `real_stateful_test_plugin_l1_created_capture_begin_unsupported` は、instantiate直後の `Created` で `BeginStateCapture` が `Err(HostError::Unsupported)`、`CaptureState { mode: AdHoc }` が `Err(HostError::PluginFailed)` となり、いずれも agreement context/token、capture bytes、provenanceを返さないことを確認する。同じinstanceのinit後beginが `LifecycleState::Initialized` boundaryのcontextを返す対照はphase-dependent capabilityの区別を示すものであり、capture bytesとprovenanceを伴うInitialized positive capture evidenceは `real_stateful_test_plugin_l1_initialized_coordinated_capture_positive` が別途示す。`NotRun` はlane未実行、`Unknown` は能力未確立、`Unsupported` は問い合わせたlayer/lifecycleでのdefined非対応、`NotApplicable` は設計上positive scope外を意味する。`Created` positiveを `NotRun` と書いて後続実施対象のように扱わない。

bridge capability matrixはbackend/layer単位の`CapabilityLevel`を持ち、lifecycleごとのcellを持たない。ここで使う`NotApplicable`はevidence matrix上の状態語であり、bridge matrixへ新しいcapability levelを追加する意味ではない。bridge matrixのscoped `Verified` noteは、positive evidenceが観測されたlifecycle/layer/fixture scopeへ限定して読む。`Created` positiveを`Unknown`へ落とす必要はないが、`Initialized`/`Activated`のscoped evidenceから`Created`へ昇格してもいけない。

## evidence rule

Passは実際に実行しexit 0だったlaneだけに付ける。artifact不在・時間・環境で実行できないlaneはNotRun/Failとし、補助的な直接cargo実行は「補助証拠（canonical = mise）」と明記する。merge後CIが統合検証であり、local passをintegration acceptanceへ転用しない。既存のInitialized/Activated positive evidence、expiry realtime、echo mismatch、byte==`SaveState` oracle、capability matrixのscoped `Verified` は観測されたlayer/lifecycle/fixture scopeだけを示し、Createdを証明しない。

## canonical real ABI lane

- `mise run test-l1-real-plugin` が canonical laneであり、両形式の`l1_stateful_test_plugin_e2e`を実行する。
- mutationを使うcaseはL1 data planeのordering contractに従い、delivered audioでgateする。
- positive captureは`Initialized`または`Activated`のstable non-processing boundaryで、`HostCommand::BeginStateCapture`→`HostReply::StateCaptureAgreement`、`CaptureState { mode: Agreed }`→`HostReply::CapturedState`、`StateCaptureProvenance::VerifiedAgreement`、token一致、capture bytesと同一stateの`SaveState` bytes一致をassertする。`Initialized`は両stateful L1 testの`real_stateful_test_plugin_l1_initialized_coordinated_capture_positive`、`Activated`は`real_stateful_test_plugin_l1_coordinated_capture_matrix`のpositive legが観測する。いずれのevidenceも`Created` positiveへ転用しない。
- expiry realtime legは即時controlでpositive captureを確認した後、別tokenをbeginし、fake clock/mock time/test-only time injectionなしに30,000 ms + 500 ms marginを実時間で経過させる。待機中はlifecycle/restore/processing/supersede/token mutationを行わず、同一tokenの`CaptureState`が`Err(HostError::InvalidValue)`でfail-closedすることをassertする。
- echo-mismatch legは同一test内で先に通常のexact-echo positive controlを通し、次にfixture-private sentinel gain `f64::MIN_POSITIVE`のrestoreでそのinstanceだけwrong echoをarmする。新しいtokenをbeginし、plugin acknowledgement成功後の成功echoで`nonce`だけを`wrapping_add(1)`ずらし、`CaptureState`が`Err(HostError::PluginFailed)`、bytes/provenance非返却、同token retryが`Err(HostError::InvalidValue)`であることをassertする。制御はinstance-scopedであり、default `test_stateful`経路やprocess-wide stateではwrong echoを有効化しない。

## rf#1071 offline integration matrix（follow-up slice）

| case | expected | implementation |
| --- | --- | --- |
| offline positive initial state at Activated | Pass, Agreed + `VerifiedAgreement` + exact echo consumed + bytes equal `SaveState` | both `l1_offline_render_test_plugin_e2e.rs` |
| offline byte-only/ad-hoc/host-stable input | Pass as negative, never offline `Verified` | bridge constructor regression plus both offline harnesses |
| offline capture capability unsupported | Pass as negative, typed `Unsupported`, `verified_issued=false` | both offline harnesses using `test_fault` |
| offline token reuse/mismatch class | Pass as negative at bridge validation boundary, no fake runtime success | bridge regression plus harness matrix |

## 既存証拠の適用範囲

[受入条件と既存証拠の照合](../../evidence/rf1072/closeout-scope-evaluation.md)により、現行Issueのprovider側受入範囲に追加のfixture・adapter・host実装や実測範囲の拡張は不要と判断した。wire roundtripの対象であるcapture familyはv11で追加した。v12は`QueryProvenance`、現行v13はparameter snapshotの追加であり、capture familyを再定義していない。

real ABIの`Created` positiveは`NotApplicable`である。`Initialized`/`Activated`のpositive実測とbridge matrixのL1・VST3・CLAPの`coordinated_state_capture = Verified`は、明示的にopt-inした両`test_stateful`のfixture-private seamに限る。`state_save_restore`の検証、標準state verbのみのplugin、市販plugin一般、consumerのquality昇格には読み替えない。

Synvelis/AudioLensのpin・コード更新と`StateCaptureQuality`、Recipe、Project、compatへの採用、rf#1071 offline renderの独立残件、merge後の対象SHAに対するOS-L1／3OS統合CIは別gateである。文書検証によってruntime laneをPassに更新しない。
