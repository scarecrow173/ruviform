---
id: "DESIGN-rf1072coordinatedcapture"
type: "design"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation"
created: "2026-11-29"
updated: "2026-11-29"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1072"
    - "docs/specs/rf1072-coordinated-state-capture.md"
  implements:
    - "docs/specs/rf1072-coordinated-state-capture.md"
  implemented-by:
    - "docs/impl/ir/rf1072-coordinated-state-capture.md"
  verified-by:
    - "docs/test-specs/rf1072-coordinated-state-capture.md"
  related:
    - "docs/designs/plugin-isolation.md"
    - "docs/designs/rf1071-offline-render-support.md"
  defers:
    - "VST3/CLAP adapter and fixture coordinated-capture negotiation"
    - "real ABI positive evidence"
    - "integration with rf#1071 offline attestation vocabulary"
---

# rf#1072 — coordinated state capture agreement foundation design

## 目的

state byte列の成功だけでは、hostとpluginが同じ capture point に合意したことを示せない。本設計は、byte列から独立した **agreement capability / token / outcome provenance** を中立APIとして定義し、consumerが少なくとも次を区別できるようにする。

- verified agreement（hostが検証可能な単発token protocolが完了）
- host-only stable non-processing boundary（ agreementなしの安定境界）
- no agreement / unverified（例: processing中）
- no state/capability（defined `Unsupported`）

本書は foundation contract と production `ruviform-plugin-l1-runner` mock positive pass-through を含む現在の authoritative contract である。VST3/CLAP adapter/fixture の coordinated 昇格と real ABI positive evidence は後続であり、本書はそれらを `Unsupported`/`Unavailable`/未実測として扱う。

## token の公開契約

`StateCaptureToken` は opaque な host-minted single-use token である。

- **issuer**: 1 instance に1つの host-side `StateCaptureIssuer`。L0では `InProcessHost` が直接 issuer を保持する。L1では child process内の host-side runner control planeが issuer/validatorであり、parent proxyは issuerではなく metadata transportである。production `ruviform-plugin-l1-runner` は instance entryごとのissuerを持ち、`l1-test-worker` も fixtureとして同じ semanticsを再現する。pluginやconsumerは issuerではない。
- **scope**: 現行は `StateCaptureScope::InstanceState` のみ。instanceの host-visible state byte列全体を指す。tokenは byte列の checksum・version・integrity proofではない。
- **generation**: issuerの invalidation epoch。lifecycle transition、host-mediated restore/mutation boundary、instance destroy/rebind、またはfail-closed validation violationで進む。旧generationのtokenは staleとして rejectする。
- **nonce**: generation内で単調な一意値。cryptographic secretではなく、exact echoとtable照合のための protocol nonceである。
- **expiry**: issuer-local monotonic clock上の deadline（現行30秒）。wire上の `expires_at_ticks` は exact echoとissuer検証のためのopaque値であり、他processやwall-clock deadlineとして意味を持たない。
- **single use**: capture attempt開始前にconsumeする。plugin capture hookが失敗してもreuseできない。
- **invalidation**: lifecycle transition（processing再開を含む）、restore成功/失敗を問わないhost-mediated restore attempt、instance destroy/rebind、unknown/stale/reused/expired/mismatched tokenの提示、processing中capture attemptで無効化する。同一instanceで新しいagreementを開始すると未使用の旧agreementを supersedeする。

## protocol sequence と lifecycle ordering

1. callerが `HostCommand::BeginStateCapture` を送る。
2. hostは instance lifecycleが `Created`/`Initialized`/`Activated` の stable non-processing boundaryにあることを確認する。`Processing`/`Failed`/`Destroyed`では mintせず `Err(HostError::InvalidValue)` でfail-closedする。
3. hostは candidate tokenをmintし、pluginの `begin_state_capture(context)` acknowledgement hookを呼ぶ。
4. hook成功時だけ `StateCaptureContext` をcallerへ返す。hook失敗時はcandidateをinvalidateし、hook errorを返す。
5. callerが `HostCommand::CaptureState { mode: Agreed { token } }` を送る。
6. hostはstable boundaryを再確認し、tokenをcapture hook実行前にconsumeする。unknown/stale/reused/expired/mismatched tokenは `Err(HostError::InvalidValue)` でfail-closedし、pending tokenもinvalidateする。
7. pluginの `capture_state_with_agreement(context)` はbytesとexact token echoを返す。echoが一致しなければhostはbytesをdropし `Err(HostError::PluginFailed)` を返す。
8. 全て成功した場合だけ hostが `StateCaptureProvenance::VerifiedAgreement { token, lifecycle }` を構築する。pluginやwire peerが自ら provenanceを選ぶことはない。

`AdHoc` captureは既存byte captureに近いが、bytesに加えてhost observationだけを返す。stable boundaryなら `HostStableBoundary`、processing中なら `Unverified`である。`AdHoc`成功はverified agreementへ昇格しない。

## 検証強度と正直な限界

verified agreementが意味するのは、hostが stable boundaryを観測し、host-minted single-use tokenを発行し、plugin acknowledgementが成功し、capture replyのexact echoをhostが照合したことである。buggy/malicious pluginがprivate mutation sourceを実際に冻结したこと、byte列内容が正しいこと、plugin宣言capabilityが正しいことまでは証明しない。それらはplugin-declared evidenceまたはfixture/real ABI検証の責務である。

`StateCaptureCapability::Declared` はhook実装の宣言にすぎず、capture evidenceではない。defaultは `Unsupported`であり、byte-only `save_state`が成功しても coordinated/verified に昇格しない。

## L1 trust model

wire v11は token/context/mode/outcome provenanceをlosslessに運ぶが、wire自体はagreementを成立させない。trust boundaryは次のとおりである。

- parent proxy/composite hostは command/reply metadataを転送し、reply kind pairingを検証する。
- child側 host control planeがtoken issuer/validatorであり、lifecycle boundaryとsingle-use tableを所有する。
- plugin acknowledgementとechoはplugin participation evidenceであり、parentが独立にplugin内部を検証した意味ではない。
- production `ruviform-plugin-l1-runner` はcapture familyをadvertiseし、instance entryごとのchild-side issuerで `BeginStateCapture`/`CaptureState` を plugin hookへpass-throughする。`l1-test-worker`もfixtureとしてfamilyをadvertiseし、同じhost-side issuer semanticsを再現する。capture bitはmechanism advertisementであり、任意pluginがcaptureに対応することを意味しない。capability-less/default pluginではtokenをmintせずdefined `Unsupported`を返す。video runnerはこのfamilyをadvertiseしない。

wire versionは exact negotiationを維持する。v10 peerとのversion mismatchは既存どおり handshake failure（host surfaceでは`HostError::Ipc`）であり、unknown verbを成功へ潰さない。同じv11でcapture bitをadvertiseしないchildにはdefined `Unsupported`を返す。

## failure semantics

- unknown/stale/reused/expired/mismatched token: `InvalidValue`、成功へ潰さない。
- processing中またはstableでないboundary: begin/capture agreementは`InvalidValue`。
- plugin acknowledgement/capture hook failure: hook errorを返し、tokenはconsumeまたはinvalidate済み。
- token echo mismatch: `PluginFailed`、bytesは返さない。
- layer未対応: `Unsupported`。unknown wire discriminantは`WireError::Malformed`でprotocol violationとしてfail-closedする。

RT process pathにはallocation・blocking・lock・OS I/Oを追加しない。agreement確立と検証はnon-RT command planeだけで行う。

## rf#1071 との関係

rf#1071の offline render initial state digest/attestationはrender equivalence scopeの検証であり、本capture tokenとは別の概念である。両者の語彙統合、capture provenanceとoffline attestationの相互参照は後続 sliceに残す。本 slice は統合済みと主張しない。
