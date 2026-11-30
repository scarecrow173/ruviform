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

- capture familyはwire v11、`QueryProvenance`（rf#1071）はv12、parameter snapshot（rf#1090）はv13で追加した。現行 `WIRE_VERSION` は13であり、capture familyのtagと意味はv11のまま維持する。
- command tags: `BeginStateCapture = 32`、`CaptureState = 33`。
- reply tags: `StateCaptureAgreement = 11`、`CapturedState = 12`。
- `Hello.capabilities` bit 1をstate-capture familyとし、unadvertised childへの同family送信前にdefined `Unsupported`を返す。
- unknown scope/mode/provenance discriminantはdecode `Malformed`でfail-closedする。
- exact wire version negotiationは維持し、v10 peerとの混在はhandshake failureとして成功へ潰さない。

## Provider側の受入範囲

[受入条件と既存証拠の照合](../../evidence/rf1072/closeout-scope-evaluation.md)により、現行Issueのprovider側受入範囲には追加のfixture・adapter・host実装や実測範囲の拡張は不要と判断した。両ABIの`Created` negativeは実測済みだが、real ABIの`Created` positiveは`NotApplicable`である。`Initialized`/`Activated`のpositive実測とbridge matrixのL1・VST3・CLAPのscoped `Verified`は、観測したruviform `test_stateful`のfixture-private explicit opt-in seamに限る。`state_save_restore`とは別の能力であり、標準state verbのみのplugin、市販plugin一般、consumerのquality昇格へは転用しない。

Synvelis/AudioLensのpin・コード更新と`StateCaptureQuality`、Recipe、Project、compatへの採用はdownstreamに残る。rf#1071へのcapture provenance語彙の接続は実装済みだが、同Issueのoffline renderの独立残件と、merge後の対象SHAに対するOS-L1／3OS統合CIはこの文書更新では満たさない。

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
