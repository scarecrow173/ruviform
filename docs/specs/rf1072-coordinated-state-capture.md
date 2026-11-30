---
id: "SPEC-rf1072coordinatedcapture"
type: "spec"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation spec"
created: "2026-11-29"
updated: "2026-11-30"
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

1. agreement token/capabilityの公開契約をdesign/rustdocに定義する。issuer、scope、generation、expiry、invalidation、processing/lifecycle ordering、L1 trust boundary、failure semanticsを含む。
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

## wire要件

- `WIRE_VERSION = 11`。
- command tags: `BeginStateCapture = 32`、`CaptureState = 33`。
- reply tags: `StateCaptureAgreement = 11`、`CapturedState = 12`。
- `Hello.capabilities` bit 1をstate-capture familyとし、unadvertised childへの同family送信前にdefined `Unsupported`を返す。
- unknown scope/mode/provenance discriminantはdecode `Malformed`でfail-closedする。
- exact wire version negotiationは維持し、v10 peerとの混在はhandshake failureとして成功へ潰さない。

## 本 slice で残すもの

consumer更新は実装しない。rf#1071語彙統合はcapture provenance integration sliceで実装したが、real ABI evidenceはruviform `test_stateful` fixtureのopt-in seamに限定され、標準state verbのみのpluginや市販plugin一般へ昇格しない。Created boundaryは後続として正直に記録する。echo-mismatch専用fixture legとexpiry実時間待ちlegは両ABIのreal ABI stateful L1 testで実施済みだが、これらはAC8全項目やIssue closeを意味しない。

## fixture-private ABI要件

- VST3は`RVFSTATECAPT0001`のversioned `FUnknown` custom interface、CLAPは`ruviform.state-capture` versioned extensionを使う。contract versionは両方とも`1`。
- scope/boundary/lifecycle discriminantとreserved fieldはdesign文書の固定値に従い、unknown valueはfail-closedとする。
- adapterはhost-minted tokenを改変せずpass-throughし、exact echo確認後にstandard state verbでbytesを取得する。token/metadataをRFST byte列へ埋め込まない。
- `Declared`はlive ABI object上のversion handshake成功だけを意味し、標準state verbやfixture/descriptor名を根拠にしない。
- echo-mismatch negative evidence専用の制御はfixture-privateかつinstance-scopedでなければならない。本実装ではfixture-private sentinel gain `f64::MIN_POSITIVE`のrestoreだけがwrong echoをarmし、default経路はexact echoを維持する。armed instanceは正しいtoken acknowledgement後の成功echoで`nonce`だけを`wrapping_add(1)`ずらし、hostは`PluginFailed`でfail-closedする。unknown/stale token、expiry、seam failure、save failureとは区別する。

## rf#1071 offline attestation integration要件（implemented in the follow-up slice）

- offline positive evidenceへ使えるのは stable non-processing boundaryの Agreed captureと `VerifiedAgreement` provenanceだけである。
- `HostStableBoundary`、`Unverified`、byte-only save、capability unsupported、processing中captureは offline `Verified`へ昇格しない。
- agreement tokenはephemeralであり、offline scope identityへraw token/generation/nonce/expiryを混ぜない。token結果だけを outcome evidenceへ分類記録する。
- capture bytesと同一state `SaveState` bytesの一致はequivalence checkであり、byte-only saveを coordinated capture provenanceへ昇格する根拠ではない。
