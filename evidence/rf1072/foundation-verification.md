# rf#1072 coordinated state capture foundation — local verification evidence

Date: 2026-11-29  
OS: Microsoft Windows NT 10.0.26300.0（Git Bash/cygwin shell）  
Branch: `feat/1072-coordinated-state-capture`  
Implementation verification baseline: `495df80ff311ecea4aed8079d3971a3985030768`  
Scope: foundation slice only。これは local validation であり、merge 後 CI を統合検証証拠として代替しない。最終 PR head は本 evidence 更新を含む docs/evidence-only descendant of `495df80ff311ecea4aed8079d3971a3985030768` であり、コード検証 baseline から implementation diff を追加しない。

## Canonical verification lanes（canonical = mise）

| command | exit | result | notes |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | final workspace format check。初回は変更ファイルの rustfmt diff で Fail、修正後 Pass。 |
| `mise run check ruviform-plugin-core` | 0 | Pass | additive core API/wire v11 compile。 |
| `mise run lint ruviform-plugin-core` | 0 | Pass | clippy。初回 `too_many_lines` 等で Fail、helper 抽出後 Pass。 |
| `mise run test ruviform-plugin-core` | 0 | Pass | wire roundtrip/fail-closed、issuer単体、doctestを含む。 |
| `mise run check ruviform-plugin-host` | 0 | Pass | host/composite/l1-test-worker compile。 |
| `mise run lint ruviform-plugin-host` | 0 | Pass | clippy。初回 fixture worker `too_many_lines`、helper 抽出後 Pass。 |
| `mise run test ruviform-plugin-host` | 0 | Pass | host lib 243件、editor/L1/e2e/doctestを含む最終run。`composite_l1_state_capture_agreement_roundtrip_and_fail_closed`、`l0_capture_wrong_echo_is_plugin_failed_without_delivering_bytes`、`l0_capture_adhoc_reports_boundary_without_promoting_and_default_plugin_is_unsupported` の processing leg を含む。 |
| `mise run check ruviform-plugin-export` | 0 | Pass | production runner consumer nonbreakage。 |
| `mise run lint ruviform-plugin-export` | 0 | Pass | production runner consumer nonbreakage。 |
| `mise run test ruviform-plugin-export` | 0 | Pass | L1 runner e2e 26件、video runner e2e 20件等。runner binary artifactも生成。 |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix compile。 |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix lint。 |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | capability matrix unit/e2eを含む。 |
| `mise run check ruviform-plugin-vst3` | 0 | Pass | downstream compile nonbreakage。adapter変更なし。 |
| `mise run test ruviform-plugin-vst3` | 0 | Pass | downstream test nonbreakage。coordinated fixture evidenceではない。 |
| `mise run check ruviform-plugin-clap` | 0 | Pass | downstream compile nonbreakage。adapter変更なし。 |
| `mise run test ruviform-plugin-clap` | 0 | Pass | downstream test nonbreakage。coordinated fixture evidenceではない。 |
| `mise run check-l1-real-plugin` | 0 | Pass | real plugin harness compile lane。 |
| `mise run lint-l1-real-plugin` | 0 | Pass | real plugin harness lint lane。 |
| `mise run test-l1-real-plugin` | 0 | Pass | 既存 real stateful plugin L1 state byte tests（VST3 5件、CLAP 7件）。coordinated capture evidenceではない。 |

補助証拠（canonical = mise）: targeted な `mise exec -- cargo test --locked -p ruviform-plugin-host --test l1_proxy_e2e runner_bin_serves_real_gain_plugin` は exit 0 / Pass。production runnerがcapture bitをadvertiseせず `BeginStateCapture`/`CaptureState` が defined `Err(HostError::Unsupported)` になることを確認した。同じく targeted `composite_l1_state_capture_agreement_roundtrip_and_fail_closed` は exit 0 / Pass。追加した wrong-echo/AdHoc processing matrix は補助targeted testではなく canonical `mise run test ruviform-plugin-host`（exit 0）に含まれる。

## Acceptance-oriented evidence matrix

| acceptance area | result | evidence / remaining truth |
| --- | --- | --- |
| agreement token/capability contract | Pass（foundation docs/rustdoc） | `docs/designs/rf1072-coordinated-state-capture.md` と core rustdocがissuer/scope/generation/expiry/invalidation/lifecycle ordering/L1 trust/failureを定義。 |
| neutral plugin-core API | Pass | `Plugin::{state_capture_capability,begin_state_capture,capture_state_with_agreement}`、outcome/provenance API。core tests Pass。 |
| byte-only backward compatibility / no implicit promotion | Pass | default capability/hookは `Unsupported`。L0 negative fixtureでbyte-only `save_state`がverifiedへ昇格しないことを確認。 |
| HostCommand/HostReply/wire lossless propagation | Pass（foundation lanes） | wire v11 roundtrip/fail-closed、L0、composite、`l1-test-worker` e2e Pass。production runner positive pass-throughは未実装・Unsupported。 |
| VST3/CLAP adapter honest negotiation | Unsupported（out of scope） | adapterは変更せずcapture negotiation surfaceなし。matrixは両adapterを `Unavailable`。 |
| VST3/CLAP real ABI fixture capability | NotRun/Unsupported（out of scope） | fixture変更なし。real ABI positive coordinated evidenceはない。 |
| L0/L1 positive measured distinction | Partial Pass（foundation only） | L0 fake-plugin laneは `Verified`。L1はfixture propagationを検証したがproduction runner/real ABI positive evidenceがないため matrix は `Declared`。 |
| negative matrix | Partial Pass（foundation only） | unknown/stale/reused/mismatched token、restore invalidation、processing boundary、default unsupported、wrong exact-echo（`Err(HostError::PluginFailed)`、bytes非配送、token consume）、AdHoc processing `Unverified` provenanceをL0/core/wire/fixture lanesで検証。real ABI/fixture negative legsは未実施。 |
| bridge capability matrix separation | Pass | `coordinated_state_capture`は`state_save_restore`と独立。L0 Verified、L1 Declared、CLAP/VST3 Unavailable。 |

## Explicit non-evidence

- production `ruviform-plugin-l1-runner` positive pass-through: **Unsupported / not implemented in this slice**。
- VST3/CLAP adapter/fixture coordinated promotion: **Unsupported / not implemented in this slice**。
- real ABI positive coordinated capture evidence: **NotRun / no harness exists in this slice**。
- rf#1071 offline attestation vocabulary integration: **NotRun / deferred**。
- merge後 main SHA に対する必須CI: **NotRun locally**。統合検証はmerge後CI証拠。
- `*-full`、Feature Matrix、MSRV、3OS横断: **NotRun**。daily/branch CIへ委譲。
