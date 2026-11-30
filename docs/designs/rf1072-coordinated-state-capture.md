---
id: "DESIGN-rf1072coordinatedcapture"
type: "design"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation"
created: "2026-11-29"
updated: "2026-11-30"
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
    - "integration with rf#1071 offline attestation vocabulary"
---

# rf#1072 — coordinated state capture agreement foundation design

## 目的

state byte列の成功だけでは、hostとpluginが同じ capture point に合意したことを示せない。本設計は、byte列から独立した **agreement capability / token / outcome provenance** を中立APIとして定義し、consumerが少なくとも次を区別できるようにする。

- verified agreement（hostが検証可能な単発token protocolが完了）
- host-only stable non-processing boundary（ agreementなしの安定境界）
- no agreement / unverified（例: processing中）
- no state/capability（defined `Unsupported`）

本書は foundation contract、production `ruviform-plugin-l1-runner` pass-through、および VST3/CLAP adapter と両 `test_stateful` fixture の fixture-private negotiation を含む現在の authoritative contract である。real ABI positive evidence は ruviform `test_stateful` fixture の明示的 opt-in seamに限定され、標準state verbのみのpluginや市販plugin一般の能力を意味しない。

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

## fixture-private negotiation ABI（test_stateful opt-in）

real ABI adapterは capability推断を行わない。`Declared` は、live plugin objectが次の ruviform-private versioned seamを公開し、version handshakeに成功した場合だけである。標準state verb、fixture名、descriptor名、他のruviform-private seamの存在は根拠にしない。seam不在、incomplete vtable、unsupported version、初期化前でABI objectが存在しない場合は coordinated capabilityを宣言しない。

### 共通token encoding

両ABIで token fieldは固定幅 integerとしてlosslessに渡す。`generation`/`nonce`/`expires_at_ticks`は`u64`、`scope`/`boundary`は`u32`である。`expires_at_ticks`はissuer-local opaque valueであり、plugin側wall-clock/deadlineとして解釈しない。scope discriminantは `InstanceState = 0`、boundary discriminantは `Created = 0`、`Initialized = 1`、`Activated = 2`、`Processing = 3`、`Failed = 4`、`Destroyed = 5` で固定する。unknown value、非零reserved field、null out pointerはfail-closedである。pluginは acknowledgement/echo participationだけを行い、issuer・validator・expiry evaluatorではない。

### VST3 `IRvfStateCapture` v1

VST3では ruviform-private TUID `RVFSTATECAPT0001`（16 bytes）を持つ `FUnknown` custom interfaceを component objectが公開する。vtableは `FUnknownVtbl` の後に `contract_version`、`begin_state_capture`、`capture_state_echo` をこの順で持つ。`contract_version(this, 0, 0)`は`1`を返す。

`begin_state_capture(this, generation, nonce, scope, boundary, expires_at_ticks, reserved)`は acknowledgementだけを行い、入力contextをfixture instanceのlast-acknowledged contextとして記録する。`capture_state_echo`は同じtoken fieldsと、exact echo用の `out_generation`/`out_nonce`/`out_scope`/`out_expires_at_ticks` out pointerを受ける。last acknowledgementと一致しない、未知discriminant、reserved非零、out pointer不正は defined rejectionである。成功時は入力tokenをbyte-for-byte equivalentな固定幅値としてechoする。byte列はこのseamに乗せず、echo成功後にadapterが既存の standard state verbsで取得する。

### CLAP `ruviform.state-capture` v1

CLAPでは `ruviform.state-capture` extensionを `test_stateful`だけが登録する。vtable field orderは `contract_version`、`begin_state_capture`、`capture_state_echo`。関数signatureとencodingはVST3版と同じ論理layoutを持ち、返り値はCLAP private seamの先例に従う`bool`である。`false`はdefined rejectionであり、capability handshake以外で成功へ潰さない。`ruviform.state-permission`や`ruviform.editor-ops`はcapture capabilityと無関係である。

### fixture-private wrong-echo negative control

positive protocolの既定はexact echoである。negative validation用にだけ、両`test_stateful` fixtureはinstance-scopedのexplicit controlを持つ。通常のstate restoreでfixture-private sentinel gain `f64::MIN_POSITIVE`をrestoreしたinstanceだけが、正しいpresented tokenをacknowledgeし、token一致検証を通したうえで、成功応答のecho `nonce`をdeterministicに`wrapping_add(1)`ずらす。それ以外のrestore済みgain、parameter mutation、default fixture経路はexact echoを維持し、process-wide/global stateやdescriptor名によるcapability推断は使わない。この制御はagreement metadataをRFST blobへ埋め込むものではなく、既存RFST f64 payloadのtest-onlyな値を制御信号として使う。hostはこの成功echo mismatchを`PluginFailed`でfail-closedし、bytes/provenanceを返さず、consume済みtokenのretryは`InvalidValue`である。

### adapter pass-throughとbyte責務

adapterはissuerではない。host-minted `StateCaptureContext`を改変せずprivate seamへ渡し、plugin responseのexact echoを確認した後、既存state verbでhost-visible complete state byte列を取得して `StateCaptureResponse`へ載せる。echoを取得できない、seam呼び出しが失敗する、bytes取得が失敗する場合は成功に潰さずdefined errorを返す。adapter独自にtokenを発行・再利用・検証済み扱いしない。`save_state`成功だけでは agreement capabilityにも `VerifiedAgreement`にもならない。

RFST v2 blobにはagreement metadataを埋め込まない。coordinated capture bytesは同一stateに対するstandard `SaveState` bytesとbyte-identicalでなければならない。VST3 distributed pairのcomponent/controller framing、CLAP single-stream layout、RFST v2 magic/version/checksum、v1 migration/degrade/rejection semanticsは変更しない。

### lifecycle boundaryのadapter現実

VST3/CLAP adapterは現行lifecycle設計上、ABI objectが`init`まで存在しない。したがって`Created`ではcompatible seamへ到達できず、positive real ABI evidenceは`Initialized`または`Activated`のstable non-processing boundaryに限定する。`Created`でのadapter behaviorは既存state verbと同じbad-state/capability mappingであり、Created対応のためだけにinstantiation timingを変えない。

## rf#1071 との関係

rf#1071の offline render initial state digest/attestationはrender equivalence scopeの検証であり、本capture tokenとは別の概念である。2026-11-30の capture provenance integration sliceでは、語彙だけをoffline attestation/outcomeへ接続した。positive offline `Verified`は stable non-processing boundary（現行 real ABI harnessでは `Activated`）での `Agreed` capture、`VerifiedAgreement` provenance、exact echoのsingle-use consume、capture bytesと同一state `SaveState` byte oracleのbyte一致を要求する。

ephemeral tokenそのもの、generation、nonce、expiryは offline attestation scope identityへ混入しない。offline scopeへは capability/mode/provenance class/lifecycle boundary/initial-state sourceだけを写し、token結果は evidence/outcome artifactの分類として記録する。`HostStableBoundary`、`Unverified`、byte-only save、capability unsupportedは offline positive evidenceへ昇格しない。

この統合は scoped fixture-private seamに限定される。consumer利用、Created boundaryはrf#1072残件であり、本 integrationで完了としない。echo-mismatch専用fixture legとexpiry実時間legは両ABIのreal ABI stateful L1 testで実施済みだが、これらはAC8全項目やIssue closeを意味しない。
