---
id: "TSPEC-rf1072coordinatedcapture"
type: "test-spec"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation test spec"
created: "2026-11-29"
updated: "2026-11-30"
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
| real ABI VST3/CLAP fixture positive | Pass, exact echo + `VerifiedAgreement` + bytes equal `SaveState` | both `l1_stateful_test_plugin_e2e.rs` |
| real ABI ad-hoc stable capture | Pass, `HostStableBoundary`, not verified | both stateful L1 tests |
| real ABI processing capture | Pass, agreement fail-closed; AdHoc success is `Unverified` | both stateful L1 tests |
| real ABI reused/stale/mismatched token | Pass, `InvalidValue` | both stateful L1 tests |
| real ABI no capture seam | Pass, `BeginStateCapture = Unsupported`, no token | `test_fault`/stateless fixture legs |
| real ABI save failure | Pass, capture error and no positive provenance | permission-denied fault surface where runnable |
| real ABI echo-mismatch fixture leg | Pass, `PluginFailed`, no bytes/provenance, same-token retry `InvalidValue` | `real_stateful_test_plugin_l1_capture_echo_mismatch_fail_closed` in both stateful L1 tests |
| expiry realtime wait leg | Pass, unchanged token fails closed with `InvalidValue` after real 30,000 ms + 500 ms margin | `real_stateful_test_plugin_l1_capture_expires_after_real_ttl` in both stateful L1 tests |

## evidence rule

Passは実際に実行しexit 0だったlaneだけに付ける。artifact不在・時間・環境で実行できないlaneはNotRun/Failとし、補助的な直接cargo実行は「補助証拠（canonical = mise）」と明記する。merge後CIが統合検証であり、local passをintegration acceptanceへ転用しない。

## canonical real ABI lane

- `mise run test-l1-real-plugin` が canonical laneであり、両形式の`l1_stateful_test_plugin_e2e`を実行する。
- mutationを使うcaseはL1 data planeのordering contractに従い、delivered audioでgateする。
- positive captureは`HostCommand::BeginStateCapture`→`HostReply::StateCaptureAgreement`、`CaptureState { mode: Agreed }`→`HostReply::CapturedState`、`StateCaptureProvenance::VerifiedAgreement`、token一致、capture bytesと同一stateの`SaveState` bytes一致をassertする。
- expiry realtime legは即時controlでpositive captureを確認した後、別tokenをbeginし、fake clock/mock time/test-only time injectionなしに30,000 ms + 500 ms marginを実時間で経過させる。待機中はlifecycle/restore/processing/supersede/token mutationを行わず、同一tokenの`CaptureState`が`Err(HostError::InvalidValue)`でfail-closedすることをassertする。
- echo-mismatch legは同一test内で先に通常のexact-echo positive controlを通し、次にfixture-private sentinel gain `f64::MIN_POSITIVE`のrestoreでそのinstanceだけwrong echoをarmする。新しいtokenをbeginし、plugin acknowledgement成功後の成功echoで`nonce`だけを`wrapping_add(1)`ずらし、`CaptureState`が`Err(HostError::PluginFailed)`、bytes/provenance非返却、同token retryが`Err(HostError::InvalidValue)`であることをassertする。制御はinstance-scopedであり、default `test_stateful`経路やprocess-wide stateではwrong echoを有効化しない。

## rf#1071 offline integration matrix（follow-up slice）

| case | expected | implementation |
| --- | --- | --- |
| offline positive initial state at Activated | Pass, Agreed + `VerifiedAgreement` + exact echo consumed + bytes equal `SaveState` | both `l1_offline_render_test_plugin_e2e.rs` |
| offline byte-only/ad-hoc/host-stable input | Pass as negative, never offline `Verified` | bridge constructor regression plus both offline harnesses |
| offline capture capability unsupported | Pass as negative, typed `Unsupported`, `verified_issued=false` | both offline harnesses using `test_fault` |
| offline token reuse/mismatch class | Pass as negative at bridge validation boundary, no fake runtime success | bridge regression plus harness matrix |

これらはrf#1072残件の完了宣言ではない。echo-mismatch専用fixture legは両ABIのreal ABI stateful L1 testで実施済みだが、この完了はAC8全項目やIssue closeを意味しない。expiry実時間legも維持されている。
