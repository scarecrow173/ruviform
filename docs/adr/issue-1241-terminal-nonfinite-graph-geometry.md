---
id: "ADR-1241-terminal-nonfinite-geometry"
type: "adr"
status: "accepted"
title: "Issue #1241 terminal non-finite boundary の typed graph geometry 所有境界"
created: "2026-12-10"
updated: "2026-12-10"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1241"
  changes:
    added: []
    modified: []
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "issue-1171-nonfinite-pcm-policy-seam.md"
    - "m2-typed-graph-audio-runtime-placement-stateful-rt-ownership-and-activation-reti.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "issue-1171-nonfinite-pcm-policy-seam.md"
    - "../../evidence/rf1237/terminal-nonfinite-boundary/README.md"
  refines: []
  refined-by: []
  derives-from:
    - "https://github.com/scarecrow173/ruviform/issues/1237"
    - "https://github.com/scarecrow173/ruviform/pull/1240"
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "https://github.com/scarecrow173/ruviform/issues/1171"
    - "https://github.com/scarecrow173/ruviform/issues/1237"
    - "https://github.com/scarecrow173/ruviform/pull/1240"
  defers: []
  deferred-by: []
metadata:
  adr:
    decision-makers: ["scarecrow173"]
    consulted: []
    informed: []
---

# Issue #1241 terminal non-finite boundary の typed graph geometry 所有境界

## Context

Issue #1171 は非有限 PCM に対する policy seam と、その結果を独立 oracle で観測する境界を確立した。当初の実装所有権は `Session` が組み立てる terminal device output 経路にあった。Issue #1237 はこの機構を `Session` 私有の実装から分離し、独自の routing engine を持つ consumer が typed graph へ埋め込める reusable API に抽出することを求めた。PR #1240 はその抽出として `TerminalNonFiniteBoundary` / `TerminalNonFiniteOutput` / `TerminalNonFiniteProcessor` を導入した。

抽出後の監査で、typed graph 埋め込み側に geometry 欠陥が残っていることが分かった。`TerminalNonFiniteProcessor` は prepare 時の `channels`・`max_frames` を typed node の input/output format や compiler の callback 上限と照合していなかった。input channel mismatch は欠損 channel を zero-fill し、output channel mismatch は余剰 channel を drop または zero-fill し、frames bound mismatch では positive-zero output を書きながら output frame cursor だけを進めた。いずれも consumer からは valid output と区別できなかった。

typed graph は port format を compile 時に保持する。一方で `NodeFactory::prepare` は concrete processor を `Box<dyn GraphProcessor>` へ型消去し、従来の `GraphProcessor` trait は geometry を公開していなかった。したがって問題は、型消去そのものではなく、型消去後も compiler が読める contract metadata が存在しなかったことにある。

## Decision

### 1. geometry の owner は typed compiler / publish 境界とする

`GraphProcessor` に object-safe な `io_geometry()` hook を追加する。戻り値は non-RT compile metadata `ProcessorIoGeometry` であり、RT callback では読まない。既定値は `Unspecified` であり、既存の dynamic processor と downstream implementor の contract は変えない。exact geometry を持つ processor だけが `PlanarF32SingleInputSingleOutput` を返す。

`TerminalNonFiniteProcessor` は exact planar-f32 single-input/single-output processor として、prepare 時の `channels` を input/output 双方の required channel count、`max_frames` を prepared callback 上限として公開する。input/output は format conversion をしない pass-through なので、双方とも `SampleFormat::F32` であり、sample rate は一致しなければならない。compiler は新規 install と registry reuse の双方で、この宣言を typed node の audio port shape/format および `CompilerConfig::max_frames` に照合する。不一致は次の defined compile error で activation 前に reject する。

- input channel mismatch: `CompileError::InputChannelMismatch`
- output channel mismatch: `CompileError::OutputChannelMismatch`
- compiler frames が processor scratch 上限を超過: `CompileError::FramesBoundMismatch`
- exact planar-f32 single-input/single-output の port shape、sample format、sample rate 一致を満たさない: `CompileError::ProcessorGeometryMismatch`

factory は processor の生成・reuse 判断を所有し続けるが、geometry の最終審査は行わない。理由は compiler だけが typed node format、compiler frame bound、registry reuse 後の実効 install metadata を同時に持つからである。publish 成功時は `InstalledInfo` に geometry を保存し、後続 compile で factory が `Reuse` を返した場合も同じ検査を再実行する。

### 2. RF#1171 → RF#1237 の ownership extraction

RF#1171 の owner decision は変えない。terminal device output boundary が scan/apply、positive-zero block reject、finite replacement、atomic cumulative counters、bounded `NonFiniteBlockReport` handoff、drop counter、output position を所有する。

RF#1237 の抽出では、その mechanism を reusable API へ移し、所有権を次のように分ける。

- `TerminalNonFiniteOutput`: contiguous mutable output buffer を既に持つ owner 向けの RT half。`Session` はこの形で compose する。
- `TerminalNonFiniteProcessor`: typed consumer graph 向けの adapter。input scratch の所有、copy、exact geometry declaration、terminal mechanics の一回適用を担当する。
- `Session`: device stream、callback、session lifecycle、public `Session` contract を所有し続ける。typed graph embedding の責務は持たない。
- consumer graph owner: terminal processor を graph のどこに挿すか、device sink とどう接続するかを所有する。non-finite mechanism を再実装しない。

### 3. output frame accounting を device timeline と valid output に分ける

`TerminalNonFiniteBoundary::output_frames()` は stream 上の device-timeline cursor である。finite block、policy により reject された block、geometry fault fallback block を含め、RT side が予約した全 callback frame について進む。これは「valid な terminal mechanics を通過した frame 数」ではない。

valid/fault の区別は `TerminalNonFiniteGeometryStats` が持つ。`valid_output_frames` は prepared geometry に一致し、terminal mechanics を通過した frame だけを数える。`fault_blocks`、`fault_frames`、input/output/frames-bound mismatch counter は、compile-time validation を通らなかった、または将来の hand-built runtime で発生し得る RT fallback を観測する。

compile-time validation が正規の拒否境界であるため、RT fallback は成功経路ではない。fallback は RT no-alloc/no-block を保つ範囲で positive-zero silence を書き、device-timeline cursor を進め、上記 bounded counters に記録する。event ring へは geometry fault を流さない。非有限 event の意味を混ぜず、ring capacity と drop counter の意味を変えないためである。

### 4. branch republish の counter/cursor policy

`prepare_output_branch` / `prepare_processor_branch` は同一 terminal stream の再構成である。連続世代は stream-scoped の cumulative counters と output-frame cursor を共有する。notification ring は generation-local のままとし、複数 generation を drain する consumer は `NonFiniteBlockReport::first_frame` で merge する。geometry counters も同じ stream の観測事実なので branch 間で共有する。独立した terminal stream を作る場合は branch ではなく `prepare_output` / `prepare_processor` を使う。

## Alternatives considered

### factory-only validation

factory は concrete processor を見られるが、registry reuse 時には新しい processor を見ない。また compiler の frame bound と typed port geometry の双方を factory API へ複製すると、責務が factory/compiler に分裂する。採用しない。

### RT-only validation

RT で初めて mismatch を検出する方法は、graph construction mistake を callback 開始まで隠す。zero-fill/drop をやめても、consumer が publish 時に修正できる情報がない。採用しない。RT check は compile validation をすり抜けた場合の bounded fallback に留める。

### GraphProcessor trait の breaking change

`process` signature や associated type を変えると downstream implementor を広く破壊する。object-safe default hook は既存 implementor を `Unspecified` のまま保つ。exact geometry を必要とする processor だけが opt-in する。

## Consequences

typed graph では positive geometry だけが compile/publish され、input mismatch、output mismatch、frames-bound mismatch は activation 前に defined error となる。silent channel drop/zero-fill を valid output と混同する経路は compiler では成立しない。RT fallback が発生した場合でも、valid frame count が増えず fault counter が増えるため、consumer は出力を成功として扱わない判断材料を持つ。

`Unspecified` processor には従来どおり compiler validation が入らない。これは後方互換のための意図的な逸脱であり、exact geometry を持つ processor 個別の安全網である。将来ほかの exact processor形を追加する場合は `ProcessorIoGeometry` に variant を追加し、compiler validation を同時に定義しなければならない。
