---
id: "SPEC-OwR1rj9GBJ1Hbwm0XVIIQg"
type: "spec"
status: "proposed"
title: "rf#1071 OfflineRenderSupport scoped attestation and offline verification spec"
created: "2026-11-29"
updated: "2026-11-30"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1071"
  changes:
    added:
      - "docs/designs/rf1071-offline-render-support.md"
      - "docs/test-specs/rf1071-offline-render-support.md"
      - "docs/impl/ir/rf1071-offline-render-support.md"
      - "evidence/rf1071/"
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by:
    - "docs/designs/rf1071-offline-render-support.md"
  depends-on:
    - "docs/specs/issue-198-sequential-offline-render.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/specs/issue-198-sequential-offline-render.md"
  refines:
    - "docs/specs/issue-198-sequential-offline-render.md"
  refined-by: []
  derives-from:
    - "https://github.com/scarecrow173/ruviform/issues/1071"
  derived-by:
    - "docs/designs/rf1071-offline-render-support.md"
    - "docs/test-specs/rf1071-offline-render-support.md"
  verifies: []
  verified-by:
    - "docs/test-specs/rf1071-offline-render-support.md"
  references: []
  defers:
    - "sub-max_frames split positive equivalence"
  deferred-by: []
---

# rf#1071 — OfflineRenderSupport scoped attestation foundation spec

## 目的

Issue rf#1071 のうち foundation slice として、`OfflineRenderSupport::Verified` の scope、必要証拠、attestation 有効範囲、`Unknown`/`Declared` との区別、VST3/CLAP 一般への非適用を authoritative に定義し、production bridge へ fail-closed projection の additive seam を実装する。

## slice scope

本 slice に含める。

1. scoped attestation の public contract と rustdoc。
2. production bridge が `OfflineRenderAttestation` を受け取り `PluginNode::offline_support` へ反映する additive API。
3. attestation なし、scope mismatch、未検証入力が `Verified` にならない negative test。
4. capability matrix の `offline_render` 次元と `state_save_restore` との非同一性 pin。
5. attestation なしの production `PluginNode` が render preflight で reject される回帰 test。

本 slice に含めない。

- real ABI VST3/CLAP test plugin による positive verification harness。
- positive `Verified` issuance とその実行 evidence。
- deterministic stateful fixture oracle。
- non-default block split/callback chunk の real ABI equivalence。
- L1 execution evidence。
- foundation slice当時の制約として host provenance query や wire/adapter surface の変更（後続 host provenance query sliceで実装）。

## 要求

### FR-1 scoped Verified contract

`Verified` は instance-scoped であり、plugin identity/artifact、ABI、host mode、adapter revision、sample rate/process config/block contract、transport/event program、初期 state、latency/tail、live-input presence を含む scope に限定されなければならない。VST3/CLAP 標準一般や同 plugin の別条件へ一般化しない。

### FR-2 evidence contract

positive verification は independent reference との bit-exact 一致、または block 分割と浮動小数点順序を考慮した明示的 byte/PCM oracle を必要とする。「エラーがない」だけの判定を oracle にしない。

### FR-3 fail-closed bridge projection

`attach` は attestation なしで従来どおり `Unknown` を維持する。`attach_with_offline_attestation` は positive attestationを受け取っても、attach 時に観測可能な scope が一致しなければ `Verified` に投影しない。`NotRun`/`Unsupported`/`Failed` は `Unknown`、一致した `Declared` は `Declared` に留める。

### FR-3a frame-indexed PCM scope との分離

rf#1206 `L1FrameIndexedPcmV1` は独立 scope identityである。rf#1071 offline `Verified`、capture provenance、render digest、abi/artifact provenanceは frame-indexed PCM runtime positive evidenceへ自動昇格しない。逆に frame-indexed `RuntimeVerified` は PCM delivery implementation/runtime scopeの証拠であって、offline render equivalence、real ABI identity、artifact provenance、initial-state capture provenanceを証明しない。両 scopeが必要な consumerは両方の独立 evidenceを要求する。

### FR-4 render preflight の非後退

`PreparedRender`/render preflight は、attestation なしの production `PluginNode` を含め、`Verified` 以外の processor を reject し続ける。

### FR-5 capability matrix

capability matrix に offline render support を独立次元で追加する。`state_save_restore = Verified` は offline `Verified` を意味しない。real ABI harness 未実測の間は backend 行を `Unknown` とし、`Unknown` を Pass へ読み替えない。

### FR-6 additive API

既存の `AttachConfig` struct literal 利用者を破壊しない additive seam とする。foundation sliceでは plugin-test crate、wire command、adapter host surface を変更しなかった。後続 host provenance query sliceでも、wire version bump・owned wire表現・defined `Unsupported`・別 constructor/optional bindingによって既存 lifecycle/state/GUI commandと public struct literalを破壊しない。

## 状態分類

- `Verified`: scope 内で必要な oracle による検証に合格した。
- `Declared`: 実装または adapter が対応を宣言するが未検証。supported ではない。
- `NotRun`: 必要な検証を実行していない。Pass ではなく、理由 detail を持つ。
- `Unsupported`: 対象 ABI/host mode/adapter で利用できない。Pass ではなく、理由 detail を持つ。
- `Failed`: attestation状態としては検証を実行し失敗したことを表す。silent skip ではなく、失敗分類の detail を持つ。machine-readable outcome matrixの実行結果語彙は POLICIES §3に合わせた `Fail` であり、attestation enumの `Failed` と同一文字列ではない。

## acceptance mapping（foundation slice）

- AC1（contract）: FR-1/FR-2 を rustdoc と design/spec に定義する。
- AC2（bridge projection）: FR-3 を additive API と negative testで示す。
- AC3（capability matrix）: FR-5 を `cap.rs` と regression testで示す。
- AC9 のうち foundation regression: FR-4 を production bridge integration testで示す。

AC4-7 は positive harness sliceで、AC8 crash/timeout injection matrixは AC8 residual sliceで実行する。render program digest runtime 照合、rf#1072 capture provenance語彙統合、host provenance queryは統合済みの要件である。sub-`max_frames` split positive化は後続であり、Passへ読み替えない。


## AC4-7 positive harness requirements（implemented in this slice）

- FR-7: VST3/CLAP `test_stateful` real ABI fixture を production scan/load/instantiate/activate/start/attach 経路で L1 spawn し、`PreparedRender` + production `render()` で駆動する。
- FR-8: deterministic input/gain event program、initial state provenance、latency/PDC、tail を含む独立 oracle と `to_bits` bit-exact 比較を行う。
- FR-9: provisional measurement と final attestation confirmation を分け、oracle 一致前の provisional input を最終 Verified evidence にしない。
- FR-10: non-default callback chunk が不変でない場合は、その scope の Verified を発行せず outcome matrix上の `Fail` と counter detail を記録する。
- FR-11: VST3/CLAP 両方の scoped baseline evidence がある場合だけ `Backend::L1.offline_render` を scope 限定で更新し、ABI-wide row へ転用しない。


## AC8 failure-matrix requirements（implemented in this residual slice）

- FR-12: VST3/CLAPそれぞれについて、real ABI `test_fault` fixtureの in-band `Fault` parameterで offline render中の `abort`・nonzero `exit`・`hang`を注入する。注入は production scan/load/instantiate/activate/start/attach/graph/render経路内で行い、外部kill・env var・argv・直接signalで代用しない。
- FR-13: `hang`は bounded control probeと host notificationに結び付け、`FailureCause::Timeout`または同等のauthoritative observation、使用timeout、lifecycle、exit statusを記録する。substitute/passthrough outputを成功や `Unsupported`にしない。
- FR-14: verification failure、missing artifact、crash abort/exit、timeout hang、attestation scope mismatchを同一 machine-readable outcome系列へ統合し、両ABIのcase idと artifact metadataを個別に記録する。
- FR-15: outcome schema `rf1071-offline-outcome/4`の実行結果語彙は `Pass`/`Fail`/`NotRun`/`Unsupported`とする。provisional失敗で confirmationを実行しない場合だけ `NotRun`、技術的に利用できない場合だけ `Unsupported`とし、missing artifact・crash/timeout・scope mismatchをそれらへ潰さない。
- FR-16: crash/timeoutに起因する generated output欠損を independent missing fixture artifactと混同しない。required input fixture、runner、generated output、evidence artifactを別fieldで記録する。

## capture provenance integration requirements（implemented in this slice）

- FR-17: positive harnessの canonical initial stateは、activate後かつprocessing前の stable non-processing boundaryで `BeginStateCapture`/`CaptureState` の Agreed captureから取得する。measurementとconfirmationで tokenを再利用しない。
- FR-18: capture bytesは canonical initial state serializationとして digestへ使い、同一stateの `SaveState` byte oracleと byte-identicalであることを確認する。byte一致は equivalence checkであり、byte-only saveを coordinated captureへ昇格する根拠ではない。
- FR-19: `OfflineRenderScope`/evidence/outcome schema v5（v4で導入した分類を維持するもの）として capture capability、mode、provenance、lifecycle boundary、initial-state source、agreement token結果、byte oracle一致を機械可読に保持する。raw token・nonce・expiryは stable scope identityへ混ぜない。
- FR-20: capability unsupported、byte-only save only、`HostStableBoundary`/`Unverified`、processing中capture、token reuse/stale/mismatch/echo failureは offline `Verified`へ昇格しない。real ABIで安全に発生させられない mismatchは bridge validationで fail-closedを示し、成功を偽装しない。
- FR-21: AC8 crash/timeout scaffoldは弱化しない。capture unsupportedを schema v5へ記録し、`verified_issued=false`を維持する。

- FR-22: positive harnessは render直前に actual `RenderSpec`、driver transport commands、install済み event plan、input parameterから canonical serialization v2の runtime digestを再計算し、attestation scope digestとの完全一致を確認する。digest不能・形式不正・不一致は renderを実行せず `Fail + render_program_digest_mismatch`、`verified_issued=false` とする。
- FR-23: 両ABIの real ABI L1 negative regressionで、attested programと runtime programが異なる入力が offline preflightを通過しても runtime gateでrejectされ、`transport_program_digest_match=false`、attestation/runtime両digest、render未実行を schema v5へ記録する。


## host provenance query requirements（implemented in this slice）

- FR-24: hostは instance handleを対象に descriptor、artifact identity、ABI、host mode、adapter revision、instance identityを分離した `PluginProvenance` を返す。各次元は `Unsupported`/`Unknown`/`Value` と authorityを区別し、descriptorを `HostObserved` と偽らない。
- FR-25: artifact/ABI/adapter revisionは adapterが実際にloadした対象から観測する。adapter revisionは adapter crate version（`CARGO_PKG_VERSION`）であり、workspace git commitや test helperの値を自己循環で authoritative evidenceにしない。測定不能な次元は推測せず defined `Unsupported`/`Unknown` とする。
- FR-26: L1では wire v12の bounded encode/decode、roundtrip、unknown verb fail-closed、reply-kind mismatch rejectionを維持する。childは artifact/ABI/adapter revisionを報告し、parentが host modeと public instance tokenを overlayする。
- FR-27: bridgeは attach時に query結果と attestation scopeを descriptor/artifact/ABI/host mode/adapter revision/instance identityで独立照合する。query不能、authority mismatch、missing provenance、または1次元の不一致で `Verified` にしない。照合は non-RT path限定とする。
- FR-28: instance identityは process id、host run id、slot、generationを含む opaque tokenで、同一binaryの別instanceとslot再利用を区別する。attestationは measurement instance tokenへ結び付け、別instance/別binary mismatch negativeを VST3/CLAP real ABI L1 production経路で記録する。
- FR-29: outcome schema v5は provenance query status、各照合次元、instance binding、detailを保持する。v4の capture/digest/crash-timeout分類を後退させない。
