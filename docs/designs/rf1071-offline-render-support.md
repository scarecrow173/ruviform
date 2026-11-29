---
id: "DESIGN-IU1lGo1bpX6HshjnfG5CFw"
type: "design"
status: "proposed"
title: "rf#1071 OfflineRenderSupport scoped attestation and real-ABI offline verification harness"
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
      - "crates/ruviform-plugin-test-vst3/tests/l1_offline_render_test_plugin_e2e.rs"
      - "crates/ruviform-plugin-test-clap/tests/l1_offline_render_test_plugin_e2e.rs"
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
    - "AC8 crash/timeout injection failure matrix"
    - "render program digest runtime verification"
    - "host provenance query"
    - "rf#1072 capture provenance vocabulary integration"
  deferred-by: []
---

# rf#1071 — OfflineRenderSupport scoped attestation foundation design

## 目的

`OfflineRenderSupport::Verified` を、plugin 実装や VST3/CLAP 標準一般の性質ではなく、**1 つの plugin instance に対する scoped verification の結果**として定義する。production bridge は attestation 入力がない限り `Unknown` のままとし、scope が一致しない入力や未検証入力を `Verified` へ昇格しない。

本書は foundation slice の authoritative contract を定める。real ABI harness、positive Verified issuance、fixture oracle、L1 execution evidence は AC4-7 slice で実装した。AC8 injection matrix、render program digest runtime 照合、host provenance query、rf#1072 語彙統合は後続である。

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

AC4-7 slice では VST3/CLAP 両方の scoped fixture baseline evidence がそろったため、`Backend::L1.offline_render` だけを scope 限定付きで `Verified` とする。`Backend::Clap`/`Backend::Vst3` は ABI 全般の能力ではないため `Unknown` のままである。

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


## AC4-7 implementation update（2026-11-29）

positive harness は VST3/CLAP `test_stateful` real ABI fixture を production scan/load/instantiate/activate/start/attach 経路で L1 out-of-process に起動し、Source → `PluginNode` → Sink の typed graph を `PreparedRender::compile` して production `render()` で駆動する。mock processor、test-only double、in-process bridge、manual `RtRuntime` loop を Pass 根拠にしない。

測定 scope は 48 kHz stereo、activation `min_frames=1`/`max_frames=8192`、baseline callback chunk 8192、L1 `lookahead_blocks=64`、latency 524288 frames、range `0..4096`、tail `Known(4096)`、live input なしである。大きな lookahead は sleep や realtime 化を使わず async L1 ring の cold-start/order race を scoped margin へ変換するためである。emitted window では warmup 64 block だけが pass-through、drop/result failure 0 を oracle とは別に確認し、残る race は retry で吸収せず Failed とする。

初期 state は `StartProcessing` 後・audio submit 前の production `SaveState` blob で確定し、documented default plain gain 1.0 を ABI 別 layout から検証する。canonical serialization は production blob bytes そのもの、transport/event program digest は input signal、range/tail/job geometry、callback chunk、initial gain、gain event frame/sequence/normalized bits を含む canonical text の SHA-256 である。

oracle は fixture source を呼ばず、documented gain law `out=in*gain` を独立実装する。gain event は frame offset で plain gain へ denormalize して切り替え、同 frame では sequence 順に後段を有効値とし、block 末尾 gain を carry する。L1 endpoint は declared latency を実際に持つため、PDC emission position `p` は input position `p` に対応する。`job_end = range_end + tail + latency` による pipeline drain を含め、`to_bits` の bit-exact 比較だけを Pass とする。

preflight が render 前に `Verified` を要求する循環は two-phase で扱う。最初の render は test-local provisional measurement input であり evidence に残さない。oracle 一致時だけ final scoped attestation を発行し、fresh instance で confirmation render を実行する。confirmation が bit-exact かつ L1 counter が clean な場合だけ positive outcome の `verified_issued=true` を記録する。

non-default probe は同一 program を callback chunk 128 で実行する。現行 L1 sequence latency は物理 submit block 基準であり、sub-`max_frames` drive では declared frame latency と一致しないため、この probe は bit-exact 不変ではなく Failed として記録し、その scope の Verified は発行しない。capability matrix promotion は baseline exact-chunk scope に限定する。sub-max split を positive にするには render driver、`PluginNode`、または host latency model の scope 外変更が必要である。
