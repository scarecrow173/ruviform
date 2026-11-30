---
id: "SPEC-rf1072coordinatedcapture"
type: "spec"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation spec"
created: "2026-11-29"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1072"
  implemented-by:
    - "docs/designs/rf1072-coordinated-state-capture.md"
    - "docs/impl/ir/rf1072-coordinated-state-capture.md"
  verified-by:
    - "docs/test-specs/rf1072-coordinated-state-capture.md"
  defers:
    - "integration with rf#1071 offline attestation vocabulary"
---

# rf#1072 — coordinated state capture agreement foundation spec

## 要求

本書は Issue rf#1072 の partial implementation contractであり、Issueをcloseしない。foundation sliceとproduction reference runner pass-throughに加えて、VST3/CLAP adapterのfixture-private negotiationと両`test_stateful` fixtureのreal ABI evidenceを対象とする。次を満たす。

1. agreement token/capabilityの公開契約をdesign/rustdocに定義する。issuer、scope、generation、expiry、invalidation、processing/lifecycle ordering、L1 trust boundary、failure semantics、Created boundaryのpositive scopeを含む。
2. `ruviform-plugin-core`にcapture bytesとは独立したcapability/outcome/provenance APIをadditiveに追加する。
3. 既存 `Plugin::save_state`/`restore_state`、byte-only `HostCommand::SaveState`、`HostReply::State`、default `HostError::Unsupported`契約を壊さない。
4. agreement未対応pluginを暗黙にcoordinated扱いしない。
5. `HostCommand`/`HostReply`/wireがagreement metadataをlosslessに運ぶか、未対応layerでdefined `Unsupported`を返す。
6. wire v11としてadditive verb/replyを追加し、roundtripとfail-closed decodeを持つ。既存tagとrf#1070 `PermissionDenied` host-error tagを再割当てしない。
7. composite hostと`l1-test-worker`でfoundation positive/negative propagationを示す。
8. production `ruviform-plugin-l1-runner`がcapture family bitをadvertiseし、instanceごとのchild-side issuerでcapable mock `GainPlugin`へpositive pass-throughする。bit advertisementはmechanism capabilityであり、capability-less pluginをcoordinatedへ昇格しない。
9. bridge capability matrixに`state_save_restore`と独立した`coordinated_state_capture`次元を追加し、実行evidenceのないbackendをVerifiedにしない。

## API要件

- `StateCaptureCapability`はplugin-declared capabilityであり、capture evidenceではない。
- `StateCaptureContext`/`StateCaptureToken`はhost-mintedであり、consumerやpluginはmintしない。
- `StateCaptureOutcome`はopaque bytesとhost-constructed `StateCaptureProvenance`を分離して運ぶ。
- provenanceは少なくとも`VerifiedAgreement`、`HostStableBoundary`、`Unverified`を区別する。
- tokenはstate byte列のchecksum/version/integrity mechanismを置き換えない。

## Created boundary契約

- `Created` は中立lifecycle上の stable non-processing boundaryであるが、現行 VST3/CLAP real ABI coordinated captureのpositive capture scopeには含めない。real ABI positive scopeは `Initialized`/`Activated` である。
- L0 in-process hostではplugin objectが `Created` から存在し得るため、controlled fake-plugin fixtureの `Created` positive evidenceはそのscopeだけで有効である。VST3/CLAP adapterは `init` までABI objectをinstantiateしないため、この結果をreal ABIへ転用しない。
- `HostCommand::BeginStateCapture` 経由の現行 VST3/CLAP adapterでは、`Created` のagreement beginはcapability query時点でdefined `Unsupported`となり、tokenをmintしない。ここでの `Unsupported` は、そのlayer/lifecycleでagreement hook surfaceへ到達できないことを示すphase-dependentな結果であり、init後のcapability不存在を証明した意味ではない。
- `Created` positive cellは `NotApplicable` とする。`NotRun` は検証laneを実行していない場合、`Unknown` はcellの能力が未確立な場合に限って使い、`Created` positiveを failureや未実施測定と混同しない。
- real ABI evidenceとして追加したのは `Created` negative contract legである。両stateful L1 testの `real_stateful_test_plugin_l1_created_capture_begin_unsupported` は、`BeginStateCapture` のdefined `Unsupported`、agreement context/tokenが返らないこと、init前ad-hoc byte captureが `PluginFailed` でbytes/provenanceを返さないこと、init後の同fixture capabilityとの区別を検証済みであり、positive evidenceと混同しない。

## consumerが区別できる公開情報

- `VerifiedAgreement` はconsumer側の `Coordinated` 相当へ使える唯一のcapture provenanceである。
- `HostStableBoundary` はhost-only stable boundary（`Quiescent` 相当の上限）であり、plugin agreementを意味しない。
- `Unverified` はno agreement/unverified（`BestEffort` 相当の上限）であり、processing中のbyte取得成功もcoordinatedへ昇格しない。
- `HostError::Unsupported` は問い合わせた操作がそのlayer/lifecycle/pluginでsupportedではないことを示す。agreement unsupportedだけではbyte-only state saveの有無を意味しないため、consumerはstate surfaceとagreement capabilityを別の事実として扱う。

## wire要件

- capture familyはwire v11で追加され、現行 `WIRE_VERSION` はrf#1071 `QueryProvenance` 追加後の12である。capture familyのtag/意味はv11のまま維持する。
- command tags: `BeginStateCapture = 32`、`CaptureState = 33`。
- reply tags: `StateCaptureAgreement = 11`、`CapturedState = 12`。
- `Hello.capabilities` bit 1をstate-capture familyとし、unadvertised childへの同family送信前にdefined `Unsupported`を返す。
- unknown scope/mode/provenance discriminantはdecode `Malformed`でfail-closedする。
- exact wire version negotiationは維持し、v10 peerとの混在はhandshake failureとして成功へ潰さない。

## 本 slice で残すもの

consumer更新は実装しない。rf#1071語彙統合はcapture provenance integration sliceで実装したが、real ABI evidenceはruviform `test_stateful` fixtureのopt-in seamに限定され、標準state verbのみのpluginや市販plugin一般へ昇格しない。Created positiveは現行real ABI coordinated captureのpositive scope外として確定し、Created negative contract legは両ABIのreal ABI stateful L1 testで実装・実測済みである。Initialized positive real ABI capture legも両ABIで実装・実測済みだが、このscoped evidenceはAC8全項目やIssue closeを意味しない。残るのはconsumer採用と、fixture/adapter/host実装を伴う broader capability/evidence expansion の要否再評価である。echo-mismatch専用fixture legとexpiry実時間待ちlegも両ABIのreal ABI stateful L1 testで実施済みだが、これらはAC8全項目やIssue closeを意味しない。

## fixture-private ABI要件

- VST3は`RVFSTATECAPT0001`のversioned `FUnknown` custom interface、CLAPは`ruviform.state-capture` versioned extensionを使う。contract versionは両方とも`1`。
- scope/boundary/lifecycle discriminantとreserved fieldはdesign文書の固定値に従い、unknown valueはfail-closedとする。
- adapterはhost-minted tokenを改変せずpass-throughし、exact echo確認後にstandard state verbでbytesを取得する。token/metadataをRFST byte列へ埋め込まない。
- `Declared`はlive ABI object上のversion handshake成功だけを意味し、標準state verbやfixture/descriptor名を根拠にしない。init前にABI objectが存在しない現行adapterでは、`Created` のseam不在を `Declared` へ潰さない。
- echo-mismatch negative evidence専用の制御はfixture-privateかつinstance-scopedでなければならない。本実装ではfixture-private sentinel gain `f64::MIN_POSITIVE`のrestoreだけがwrong echoをarmし、default経路はexact echoを維持する。armed instanceは正しいtoken acknowledgement後の成功echoで`nonce`だけを`wrapping_add(1)`ずらし、hostは`PluginFailed`でfail-closedする。unknown/stale token、expiry、seam failure、save failureとは区別する。

## rf#1071 offline attestation integration要件（implemented in the follow-up slice）

- offline positive evidenceへ使えるのは stable non-processing boundaryの Agreed captureと `VerifiedAgreement` provenanceだけである。現行real ABI offline positive scopeは `Activated` であり、`Created` positiveを必要としない。
- `HostStableBoundary`、`Unverified`、byte-only save、capability unsupported、processing中captureは offline `Verified`へ昇格しない。
- agreement tokenはephemeralであり、offline scope identityへraw token/generation/nonce/expiryを混ぜない。token結果だけを outcome evidenceへ分類記録する。
- capture bytesと同一state `SaveState` bytesの一致はequivalence checkであり、byte-only saveを coordinated capture provenanceへ昇格する根拠ではない。
