---
id: "IMPL-rf1090paramcorevocab"
type: "impl"
status: "completed"
title: "rf#1090 post-attach parameter core vocabulary implementation record"
created: "2026-11-30"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  implements:
    - "docs/specs/rf1090-postattach-param-contract.md"
    - "docs/designs/rf1090-postattach-param-contract.md"
  verified-by:
    - "docs/test-specs/rf1090-postattach-param-contract.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# rf#1090 — post-attach parameter core vocabulary implementation record

## Summary

implementation boundary 1 として、`ruviform-plugin-core` に post-attach parameter snapshot の中立語彙を追加した。owned row、host-owned capability generation、immutable snapshot、enumeration status、bounded validation、capability-relevant fingerprint、generation/tombstone transition、typed reject variant を実装した。wire、host command、bridge token validation、adapter scan、fixture、RT path、evidence lane には触れていない。

## 変更点

### `crates/ruviform-plugin-core/src/param_snapshot.rs`

- `ParamInfoOwned` を追加した。`ParamInfo` と同じ plain range/default/flags 意味論を持ちながら、name/unit を `String` で所有する。refresh table に `&'static` 参照や leak を持ち込まない。`normalize` / `denormalize` / `default_normalized` は `ParamInfo` と同じ規則を使う。
- `CapabilityGeneration` を追加した。initial publication は generation 1。tuple field を非公開にし、外部 crate が任意 generation を mint する API は提供しない。RT event payloadへは混入しない control-plane metadata である。
- `ParameterSnapshot` を追加した。generation、enumeration revision、publication 時順序の owned rows を private field に保持し、構築後の外部変更を受け付けない。
- `ParameterEnumerationStatus` と `ParameterInvalidationReason` を追加した。`Current`、prior generationを保持する `Invalidated`、`Unsupported`、`Unknown` を区別できる。
- `validate_parameter_table` を追加した。row 数上限 4096、duplicate id、reserved id `u32::MAX`、`min_value <= max_value`、finite range/default、`ParamFlags::from_bits` で decode 可能な flags を検査する。invalid table は publish しない pure validation である。
- `capability_relevant_fingerprint` を追加した。parameter id 集合、range、default、write/automation に関係する flags を canonical little-endian encoding へ写像し、既存の dependency-free SHA-256 helperで digest化する。name/unitと `HIDDEN` は display-only metadataとして除外する。row の列挙順は write routing identityではないため、id順へ canonical sortする。
- `ParameterGenerationTracker` を追加した。query、invalidation受信、failed scan、partial scan、invalid tableでは generationを進めない。capability-relevant fingerprint変更または structural invalidation後の successful publicationでは進める。structural invalidation後は fingerprint が同じでも進める。display-only refreshでは enumeration revisionだけが進む。generation/revision の `u64` overflowは silent wrapせず `GenerationExhausted` / `EnumerationRevisionExhausted` で拒否する。
- `ParameterLineage` を追加した。instance 寿命内に観測した distinct idを上限 8192 で保持し、removal tombstoneを `enumerated - current` として導出する。never-enumerated id、removed id、current idを `ParameterIdLineage` で区別する。上限超過時は tombstoneを黙って捨てず publication を拒否する。
- `ParameterScanResult` を追加し、complete/partial/failed scanを transition inputとして区別する。partial scanの rows が validに見えても publishしない。

### `crates/ruviform-plugin-core/src/param.rs`

- plain/normalized 変換の一意な実装を crate-private helperへ集約し、`ParamInfo` と `ParamInfoOwned` が同じ規則を使うようにした。公開挙動は変えていない。

### `crates/ruviform-plugin-core/src/param_write.rs`

- `ParamWriteRejection::ParamRemoved` と `CapabilityGenerationMismatch` を追加した。
- `Display` tokenを `param_removed` / `param_capability_generation_mismatch` として固定し、`UnknownParam` とは独立であることを unit testで検証した。

### `crates/ruviform-plugin-core/tests/param_snapshot.rs`

- initial publication generation 1、capability-relevant fingerprint変更による generation進行、query/failed scan/partial scan/invalidation の非進行、display-only refreshにおける revisionと generationの分離、structural invalidation後の fingerprint-identical publication、invalid table非公開、tombstone/never-enumerated 区別、lineage上限 fail-closed、typed reject tokenを検証する。

## 設計判断の記録

- **owned rowを採用、`&'static` refresh tableは不採用**: dynamic name/unitを繰り返し再列挙する tableで leakを生じさせないため。
- **generationは private fieldの epochとし、consumer/plugin mint APIは不採用**: host-owned epochという contractを型レベルで崩しにくくするため。wire decodeで必要になる raw reconstructionは後続 wire sliceの責務であり、この sliceでは公開しない。
- **`BindingGeneration` の流用は不採用**: target rebind epochと parameter capability epochは別意味であり、合成しない。
- **row順を fingerprintへ入れない判断を採用**: 要求は id「集合」を含めることであり、write routingは raw idへpinする。snapshot自体は publication時順序を保持し、UI/列挙順の観測は失わない。
- **display-only除外を `HIDDEN` にも適用**: `HIDDEN` は generic UI表示可否であって write routing/write capabilityを変えない。`AUTOMATABLE`、`MODULATABLE`、`STEPPED`、`READONLY`、`BYPASS` は capability relevantとして fingerprintへ含める。
- **SHA-256 digestを採用、非暗号学的な小型hashだけへの依存は不採用**: canonical encodingの差分が collisionによって generation非進行へ化ける余地を減らすため。新規外部依存は追加せず、既存の dependency-free implementationを再利用した。
- **tombstoneを独立した重複集合ではなく `enumerated - current` の導出として採用**: current/re-added/removedの整合を1つの invariantにし、同 id再追加時の tombstone残留を防ぐため。自動再 bind判定は実装していない。
- **`u32::MAX` を neutral snapshot reserved idとして採用**: 少なくとも CLAPの `CLAP_INVALID_ID` と衝突し、cross-ABI snapshotで安全に表現できないため。legacy `Plugin::params()` の静的 surfaceへこの制約を遡及させていない。
- **scan orchestrationは不採用**: plugin-coreは scanを実行しない。complete/partial/failedを入力として受け、non-RTの pure transitionだけを行う。ABI notificationの解釈、quiescent boundary、deactivate/reactivateは adapter/host sliceの責務である。

## Verification

最終検証は次の canonical mise laneである。OSは Windows（git bash環境）。cargo 単独実行は補助証拠であり、canonical とはみなさない。

| command | OS | exit code | verdict |
| --- | --- | ---: | --- |
| `mise run fmt-check` | Windows | 0 | Pass |
| `mise run check ruviform-plugin-core` | Windows | 0 | Pass |
| `mise run lint ruviform-plugin-core` | Windows | 0 | Pass |
| `mise run test ruviform-plugin-core` | Windows | 0 | Pass（164 unit tests、11 `param_snapshot` integration tests、14 `transport_scheduler` tests、8 `video_contract` tests、37 doctests、2 compile-fail doctests） |

最終検証前に `origin/main`（`85a53977`）を fetchし、HEAD の ancestor であることを確認した。merge commit は不要であり、`Cargo.lock` に差分はない。

## 残件

- AC2: VST3/CLAP test fixtureで deterministic な parameter removal/re-enumerationを発生させる実装。
- AC3: production ABI経路の typed reject/no misdelivery negative matrixと両 ABI検証。
- AC4: host/wire/bridge接続後の新旧 generation reject区別、wire round-trip、runtime検証。
- AC5: RT callback内 blocking re-enumerationを行わないことの実装検証/runtime proof。
- AC6: 正規 mise laneの両 ABI実行証拠と `evidence/rf1090/` artifact。
- implementation boundary 2以降: host/wire snapshot query/refresh verb、strict decode、capability negotiation、bridge token/binding validation、adapter initial snapshot/scan/fail-closed handling、fixtures/test/evidence lane。
- docs index（`docs/**/README.md`）は生成物であり、Coordinator が統合時に整備する。

## 既知の観測（本 slice の変更対象外）

- `ParamInfo::normalize` の既存実装は finite な plain/rangeでも、極端な有限値では中間の加減算が overflowしうる。本 sliceは挙動を変えず同じ規則を `ParamInfoOwned`へ再利用した。契約を変える修正は別 Issueで扱うべき残件である。
