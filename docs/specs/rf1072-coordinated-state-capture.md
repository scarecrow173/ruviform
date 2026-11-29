---
id: "SPEC-rf1072coordinatedcapture"
type: "spec"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation spec"
created: "2026-11-29"
updated: "2026-11-29"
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
    - "VST3/CLAP adapter/fixture capabilities"
    - "real ABI evidence"
---

# rf#1072 — coordinated state capture agreement foundation spec

## 要求

本書は Issue rf#1072 の partial implementation contractであり、Issueをcloseしない。foundation sliceに加えて production reference runnerのpositive pass-throughを対象とし、real ABI adapter/fixtureは後続に残す。次を満たす。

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

VST3/CLAP adapter/fixtureのcoordinated昇格、real ABI positive evidence、rf#1071語彙統合は実装しない。これらは`Unsupported`/`Unavailable`/`NotRun`または後続作業として正直に記録する。production reference runnerのmock positive evidenceはreal ABI production path evidenceへ転用しない。
