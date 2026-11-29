---
id: "DESIGN-IU1lGo1bpX6HshjnfG5CFw"
type: "design"
status: "proposed"
title: "rf#1071 OfflineRenderSupport Verified scoped attestation foundation"
created: "2026-11-29"
updated: "2026-11-29"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1071"
    - "docs/specs/rf1071-offline-render-support.md"
  changes:
    added:
      - "crates/ruviform-audio-plugin-bridge/src/attach.rs"
      - "crates/ruviform-audio-plugin-bridge/src/node.rs"
      - "crates/ruviform-audio-plugin-bridge/src/cap.rs"
    modified:
      - "crates/ruviform-audio/src/typed/runtime.rs"
      - "crates/ruviform-audio/src/render.rs"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements:
    - "docs/specs/rf1071-offline-render-support.md"
  implemented-by:
    - "docs/impl/ir/rf1071-offline-render-support.md"
  depends-on:
    - "docs/designs/issue-198-sequential-offline-render.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/designs/engine-plugin-host-integration.md"
    - "docs/designs/ruviform-architecture-design-baseline.md"
  refines:
    - "docs/designs/issue-198-sequential-offline-render.md"
  refined-by: []
  derives-from:
    - "docs/specs/rf1071-offline-render-support.md"
  derived-by:
    - "docs/test-specs/rf1071-offline-render-support.md"
  verifies: []
  verified-by:
    - "docs/test-specs/rf1071-offline-render-support.md"
  references: []
  defers:
    - "real ABI VST3/CLAP offline verification harness"
    - "positive Verified issuance and L1 evidence"
    - "deterministic fixture oracle and block-split positive proof"
  deferred-by: []
---

# rf#1071 — OfflineRenderSupport scoped attestation foundation design

## 目的

`OfflineRenderSupport::Verified` を、plugin 実装や VST3/CLAP 標準一般の性質ではなく、**1 つの plugin instance に対する scoped verification の結果**として定義する。production bridge は attestation 入力がない限り `Unknown` のままとし、scope が一致しない入力や未検証入力を `Verified` へ昇格しない。

本書は foundation slice の authoritative contract を定める。real ABI harness、positive Verified issuance、fixture oracle、L1 execution evidence は後続 slice であり、本 slice の設計上の前提にはするが実装済み・合格済みとして扱わない。

## 用語と責務

- **verification scope**: どの artifact・ABI・host mode・adapter revision・attach geometry・state/transport program・latency/tail・live-input presence を測定したかを固定する範囲。
- **attestation**: verification harness が scope と結果を運ぶ値。bridge が能力を推測する根拠ではない。
- **projection**: bridge が attach 時に観測可能な条件を照合し、attestation を `GraphProcessor::offline_support()` の tri-state へ写像すること。
- **positive evidence reference**: 再実行可能な evidence artifact/run id と、bit-exact oracle または明示的 byte/PCM oracle の識別子。`Verified` には必須。

## Verified の有効範囲

`Verified` は少なくとも以下を含む scope に限定される。

1. plugin identity/version と plugin artifact identity（binary SHA-256 または fixture version/revision）。
2. plugin ABI（VST3、CLAP、または Ruviform native fixture）と host mode（L0/L1）。
3. adapter/host implementation revision。
4. consumer-declared bus table、port format、endpoint bounds。
5. activated `ProcessConfig`（sample rate と `min_frames`/`max_frames` block contract）。
6. engine frame base、transport delivery policy、schedule budget。
7. live MIDI input leg の有無。
8. attach endpoint が報告した latency（frames）。
9. canonical initial state serialization digest。
10. canonical transport/event program serialization digest。event timing、parameter timing、transport position を含む。
11. 検証時の tail 分類と長さ。

この scope 外へ `Verified` を一般化しない。同じ plugin binary であっても、sample rate、block contract、初期 state、transport program、latency/tail、live input、host mode のいずれかが変われば別 scope である。VST3 または CLAP という plugin 標準一般へ適用される能力でもない。

## 必要証拠

positive `Verified` の証拠は、独立 reference 実行との bit-exact 一致、または block 分割と浮動小数点順序を明示した byte/PCM oracle による一致でなければならない。単に error/panic/timeout がなかった記録、smoke render、manual inspection、mock-only pass を positive evidence にしない。

`OfflineRenderEvidenceRef` は evidence artifact/run id と oracle 名・版だけを運ぶ。foundation slice の constructor は必須文字列が空でないことだけを検査し、artifact の実在や oracle 適合を検証しない。実証は後続 harness の責務である。

## attestation の状態と fail-closed projection

状態は `Verified` / `Declared` / `NotRun` / `Unsupported` / `Failed` に分類する。`NotRun`/`Unsupported`/`Failed` には分類理由の detail を必須とし、空の失敗理由で silent skip に潰さない。

- `Verified` かつ attach 時に観測可能な scope が一致 → `OfflineRenderSupport::Verified`。
- `Declared` かつ同条件一致 → `OfflineRenderSupport::Declared`。
- それ以外（attestation なし、scope mismatch、`NotRun`、`Unsupported`、`Failed`）→ `OfflineRenderSupport::Unknown`。

`Unknown` と `Declared` はいずれも supported ではない。`PreparedRender` の Exact offline preflight は従来どおり `Verified` 以外を reject する。`Failed`/`Unsupported`/`NotRun` を silent skip や成功へ潰さない。

### bridge が照合できる範囲

foundation slice の bridge は、attach 時に直接観測できる以下だけを照合する。

- bus table、port format、endpoint bounds。
- `ProcessConfig`、frame base、delivery policy、budget。
- live-input leg の有無。
- endpoint latency。

plugin artifact、ABI、host mode、adapter revision、initial state digest、transport/event program digest、tail は attach API だけから独立再証明できない。特に現行 audio `PluginHost` には descriptor query がなく、bridge は plugin identity をホストへ再問い合わせできない。したがってこれらは verification harness/issuer が scan/load/instantiate した対象に結び付けて発行する provenance であり、caller は attestation を別 instance へ流用してはならない。in-process API は暗号学的真正性保証ではない。

`PluginNode` は受け取った attestation を保持し、後続 slice が render program digest や evidence identity を追加照合できるようにする。foundation slice ではこの保持と fail-closed projection までを実装し、positive verification を発行しない。

## capability matrix

`AdapterCapability::offline_render` を独立次元として追加する。これは backend 一般の実測状況を表す matrix field であり、instance-scoped `Verified` と混同しない。`state_save_restore = Verified` は state verb の証拠であって、offline equivalence の block-split/state/transport/latency/tail oracle を満たさない。したがって state save/restore だけから offline `Verified` を導かない。

本 foundation slice では real ABI offline harness が未実装であり、全 backend の `offline_render` は `Unknown` である。これは合格ではなく未実測の正直な記録である。

## host mode の扱い

L0 と L1 は process isolation、lookahead/latency、ordering、crash/timeout 観測が異なるため、一方の証拠を他方へ転用しない。現行 real ABI VST3/CLAP adapter は in-process `create_sendable` endpoint を提供しないため、real ABI positive Verified scope は L1 を前提に設計する。L0 の attestation 型が存在しても、それだけで real ABI L0 endpoint が利用可能になる意味ではない。Ruviform native fixture の L0 structural test は real ABI evidence ではない。

## additive API 方針

既存の `attach` は変更せず、attestation なしでは常に `Unknown` のままとする。scoped attestation は additive seam `attach_with_offline_attestation` で受け取る。これにより active lease 下の plugin-test crate が行う `AttachConfig` struct literal 構築を破壊しない。

`AttachConfig` へ必須 field を追加する破壊的形は本 slice では採用しない。後続で provenance query や wire verb が必要になった場合は、plugin-host/adapter surface の変更として別途設計する。

## 設計上の残課題

- real ABI VST3/CLAP test plugin を production scan/load/instantiate/activate/start/attach 経路で組み込む offline verification harness。
- deterministic stateful fixture、initial state、parameter/event timing、transport position、latency/PDC、tail を含む independent reference oracle。
- non-default block split/callback chunk の positive equivalence または non-Verified 判定。
- verification failure、missing artifact、plugin crash/timeout、scope mismatch を機械可読 evidence で Fail/Unsupported/NotRun に分類する harness。
- render program digest と `PluginNode` 保持 attestationの実行時照合。
- host provenance query（descriptor/artifact/ABI/revision）の authoritative surface。
