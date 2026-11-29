---
id: "IMPL-rf1072coordinatedcapture"
type: "impl"
status: "completed"
title: "rf#1072 coordinated state capture agreement foundation implementation record"
created: "2026-11-29"
updated: "2026-11-29"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1072"
  implements:
    - "docs/specs/rf1072-coordinated-state-capture.md"
    - "docs/designs/rf1072-coordinated-state-capture.md"
  verified-by:
    - "docs/test-specs/rf1072-coordinated-state-capture.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# rf#1072 — coordinated state capture implementation record

## Summary

capture bytesとは独立したagreement token/capability/provenance契約を`ruviform-plugin-core`へadditiveに追加し、wire v11、L0 host、composite host、`l1-test-worker`、bridge capability matrixへfoundation propagationを実装した。後続のproduction-runner sliceでは、`ruviform-plugin-l1-runner`がcapture family bitをadvertiseし、instance entryごとのissuerでcapable mock `GainPlugin`へpositive pass-throughする。VST3/CLAP adapter/fixtureは変更せず、real ABI coordinated evidenceは作らなかった。

## Implementation

### plugin-core

- `StateCaptureScope`/`StateCaptureToken`/`StateCaptureContext`/`StateCaptureMode`/`StateCaptureCapability`/`StateCaptureResponse`/`StateCaptureProvenance`/`StateCaptureOutcome`を追加。
- host-side `StateCaptureIssuer`を追加し、single-use、generation invalidation、issuer-local monotonic expiry、stable boundary checkを1箇所に集約。
- `Plugin`にdefault `Unsupported`の`state_capture_capability`/`begin_state_capture`/`capture_state_with_agreement`を追加。`ErasedPlugin`経由でforwardする。

### wire v11

- `WIRE_VERSION`を10から11へbump。
- command tags 32/33、reply tags 11/12を追加。既存tagと`PermissionDenied` error tagは変更しない。
- token/context/mode/provenanceのencode/decodeを追加し、roundtripとunassigned discriminant fail-closed testを追加。
- `Hello.capabilities` bit 1をstate-capture familyとして割り当て。

### host/composite/L1 fixture

- `HostCommand::BeginStateCapture`/`CaptureState`と`HostReply::StateCaptureAgreement`/`CapturedState`を追加。
- `InProcessHost`はinstanceごとにissuerを保持し、lifecycle/restore commandをcapture invalidation boundaryとして扱う。
- agreed captureではtokenをplugin hook前にconsumeし、exact echoを検証してから`VerifiedAgreement` provenanceを構築する。
- compositeはL0 retargetとL1 wire mapping/reply pairingを行う。
- L1 negotiated capability gateはbit 1をadvertiseしないchildへdefined `Unsupported`を返す。
- `l1-test-worker`はbit 1をadvertiseし、fixtureとしてchild-side issuer semanticsとstate blob propagationを実装する。

### production plugin-export runner

- audio `ruviform-plugin-l1-runner`はstate-capture mechanism bitをadvertiseする。video runnerはadvertiseしない。
- `InstanceEntry`は`StateCaptureIssuer`を所有し、capability declared pluginにだけcandidate tokenをmintし、acknowledgement/capture hookへpass-throughする。
- lifecycle/restore boundaryでissuerをinvalidateし、agreed captureのtokenをhook前にconsumeする。exact echo mismatchではbytesを返さず`PluginFailed`とする。
- `AdHoc` captureは`save_state` byte oracleを共有するがprovenanceをverifiedへ昇格しない。stable boundaryでは`HostStableBoundary`、processing中では`Unverified`とする。
- reference mock `GainPlugin`だけがcoordinated capture hooksを実装する。capture bytesは既存`RFG1` save/restore oracleと同一であり、`PanicPlugin`/`UnderwritePlugin`/`GuiPlugin`はcapability-lessのままである。wrong-echo negative legはopt-in test fixture seamに限定される。

### bridge

- capability matrixへ`coordinated_state_capture`を追加。
- L0はfake-plugin host laneの実行証拠に対応して`Verified`。L1はfixture propagationとproduction reference runner mock positive pass-throughを検証したが、real ABI adapter/fixture positive evidenceがないため保守的に`Declared`のままである。CLAP/VST3はadapter negotiation surfaceがないため`Unavailable`。`state_save_restore`から昇格しないことをunit/e2e testで固定し、本sliceはmatrixを変更しない。

## Explicit non-goals left for later slices

- VST3/CLAP adapterと`test_stateful` fixtureのcoordinated capability。
- real ABI positive evidenceとreal ABI negative matrix。
- rf#1071 offline attestationとの語彙統合。
- docs index更新（Coordinatorが統合時に整備）。

## Verification record

canonical verification and evidence are recorded under `evidence/rf1072/`. This file does not treat local validation as post-merge integration acceptance.
