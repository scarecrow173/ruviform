---
id: "DESIGN-Rf1118CloseoutEvaluation01"
type: "design"
status: "proposed"
title: "rf#1118 closeout evidence evaluation 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-closeout-evaluation.md"
  references:
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
    - "docs/designs/rf1118-adapter-chunk-attribution.md"
    - "evidence/rf1118/closeout-evaluation.md"
metadata:
  issue: 1118
---

# rf#1118 closeout evidence evaluation 設計

## 評価設計

評価は evidence audit であり、新しい測定ではない。一次情報として、merge 済み PR #1140/#1141/#1142/#1143 の repository evidence、workflow artifact、Issue コメントに記録された artifact digest、merge 後 run 47023326737 / 47024616213 の artifact を使う。artifact は GitHub Actions から取得し、RunMetadata、case summary、os-endpoint sidecar、stage log、fault-case result を照合する。

判定は POLICIES.md に従い、要求状態と実行結果を分ける。複合受入条件は部分事実を混ぜて `Pass` にせず、未実施または技術的に未対応の子項目が残る場合は全体を `NotRun` / `Unsupported` とする。

## upstream SysVAD 比較の判断枠組み

upstream SysVAD 比較は driver 変因を変える実験である。しかし PR #1142 の直接対応付けでは、CPAL raw callback/playback、raw QPC、stream position、device position が単調で、write window と adapter supply cursor の対応が完全なまま、adapter callback timestamp だけが逆行した。PR #1143 はその adapter 層の契約を修正し、merge 後の 2 run で raw/effective regressions が 0 である。

この構造では、upstream SysVAD で再現しても RVF 固有 driver 説を弱める以上の原因分離にならず、upstream で非再現でも large write window / close callback という trigger が出なかっただけかもしれない。したがって upstream 比較は trigger の epidemiology を調べる価値は残るが、観測された backward jump の最初の破約層を判定する driver-independent な証拠としては必要度が低い。残る不確実性は、旧 event に write window direct evidence がないこと、driver/OS が large write window の頻度へ影響しうること、driver source probe の sampling が bounded であることである。

## input path の判断枠組み

input path の `read_interleaved` / `chunk_input_timestamp_info` は `callback` と `capture` の双方へ chunk offset を加算する。`callback` は host-observed delivery instant と公開契約で定義されるため、media frame offset を加える構造は output と同型の契約緊張を持つ。一方、`capture` は frame 0 の capture instant であり、chunk 先頭へ進めることは media timing として意味を持つ。ただし WASAPI-native path では chunk 0 の backend-measured capture と chunk 1 以降の synthesized capture が同じ `Carried` provenance を共有しうる。measured user-visible regression がないため、production 変更は行わず、measured attribution を `NotRun`、production semantics 変更を `Deferred` とする。

## consumer 影響の判断枠組み

修正後 semantics では `callback` を media position として使うことは誤用であり、media timing には `playback` を使う。consumer 側の production source を静的に照合し、AudioLens が `ruviform-audio-device` / live callback timestamp を利用していないこと、Synvelis の `ruviform-audio` output session が `OutputCallbackInfo` を無視していることを確認する。Synvelis の input placement は Windows WASAPI-native path で `frame_position` を優先するため、output callback 修正の direct impact ではない。静的照合と独立した consumer EXT-L3/OS-L1 evidence は分け、後者を実行していないことを `NotRun` とする。

## close 判定の扱い

adapter 層の原因特定と修正効果の evidence は強い。ただし strict な Issue close は、upstream SysVAD 比較 evidence の未実施、xrun/device-loss fault 子証拠の `Unsupported`、merge SHA に対する 3OS OS-L1 / independent consumer evidence の `NotRun` を残す限り行わない。本 slice はこれらを close blocker として明示し、Issue close 自体は行わない。
