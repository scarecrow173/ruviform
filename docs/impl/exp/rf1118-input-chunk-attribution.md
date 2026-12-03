---
id: "IMPLEXP-Rf1118InputChunkAttr01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 input chunk timestamp attribution 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-input-chunk-attribution.md"
  references:
    - "docs/impl/ir/rf1118-input-chunk-attribution.md"
    - "evidence/rf1118/input-chunk-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input chunk timestamp attribution 実験記録

## 実験の範囲

本書は input split chunk timestamp synthesis に対するローカル deterministic experiment を記録する。目的は、backend raw timestamp が単調でも ruviform adapter 単独で consumer-visible timestamp regression を作り得るかを分類することである。production 修正、live backend attribution、provisioned EXT-L3 受入ではない。

fixture は output PR #1142 と同型の close-backend-callback 構造を使うが、数値は input の media timing に合わせている。output の `playback` に相当する input の `capture` が連続 capture position を反映する場合、raw capture 差は packet frame count に対応する。このため first packet 1056 frames に対し next raw capture は +22 ms とした。

## experiment input

`InputCallbackState` に stereo、capacity 480 frames、48 kHz、clock domain `MONOTONIC`、capture provenance `Carried` を設定した。backend raw input は次の二件である。

| input | frames | callback ns | capture ns | frame position |
| --- | ---: | ---: | ---: | ---: |
| first | 1056 | 764,730,593,000 | 764,708,593,000 | Some(1000) |
| next | 480 | 764,740,812,800 | 764,730,593,000 | Some(2056) |

raw callback delta は +10,219,800 ns、raw capture delta は +22,000,000 ns で、test 内 assertion により両方とも単調である。`frame_position` は CPAL no-position path の再現ではなく、CPAL/WASAPI 共通 seam で position synthesis も観測するために `Some` を与えた。

## observed output

adapter は first backend input を `[480, 480, 96]` に分割し、next input を `[480]` として配送した。consumer observation は次のとおりである。

| item | frames | callback ns | capture ns | frame position |
| --- | ---: | ---: | ---: | ---: |
| 1 | 480 | 764,730,593,000 | 764,708,593,000 | Some(1000) |
| 2 | 480 | 764,740,593,000 | 764,718,593,000 | Some(1480) |
| 3 | 96 | 764,750,593,000 | 764,728,593,000 | Some(1960) |
| 4 | 480 | 764,740,812,800 | 764,730,593,000 | Some(2056) |

callback delta series は `+10,000,000, +10,000,000, −9,780,200` ns である。raw input は単調なのに consumer-visible callback series は逆行した。captures delta series は `+10,000,000, +10,000,000, +2,000,000` ns であり、この fixture では逆行しない。positions は `+480, +480, +96` frames で単調である。provenance は 4 件とも `Carried` のままである。

## classification

first broken layer は ruviform adapter の split chunk timestamp synthesis である。cause は `callback` という backend invocation instant に media frame offset を加算することである。trigger candidate は、大きな backend input buffer の分割に続いて、分割最終 chunk の合成 offset +20 ms より小さい +10.2198 ms で次 backend callback が来ることである。

`capture` の逆行は構造的に必須ではない。連続 capture stream では最終 chunk 長 96 frames = 2 ms が margin になる。raw capture 差が jitter や clock correlation error で最終 chunk offset +20 ms を下回れば逆行し得るが、live backend で測定していない。したがって capture regression は deterministic fixture では Not observed、live backend では No measured regression と記録する。

## canonical verification

| command | exit | observation |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass。vendored CPAL 由来の既存 warning あり |
| `mise run lint ruviform-audio-device` | 0 | Pass。同 warning は残るが lint lane は exit 0 |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 90、mock integration 16、doctest 6。対象 attribution test pass |

lint 初期実行では追加 test の局所変数名が `clippy::similar_names` に抵触した。`captured` と `captures` を区別できないため `capture_times` へ rename し、再実行で exit 0 を確認した。これは test 命名の修正であり、検証条件や production semantics は変更していない。

## fact / inference / unresolved

### Fact

- monotonic raw backend input から consumer-visible callback regression −9,780,200 ns が生成された。
- 同じ fixture で consumer capture series と frame position series は単調だった。
- 現行実装は nonzero offset chunk の capture provenance を `Carried` のまま返した。
- production input semantics は変更していない。

### Inference

- output で確定した invocation/media timing 混同は input の `callback` にも存在する。
- input の `capture` は output の `playback` に近い media timing なので、offset を進めること自体は否定できない。問題は callback への適用と provenance 表現に分けられる。

### Unresolved

- live input backend で capture regression が発生するか。
- CPAL no-position path で Synvelis input production が capture validation により fail-stop する頻度。
- production 修正後に provenance を `Derived` へ変えるべきか、より細かい provenance が必要か。
- upstream SysVAD 比較と EXT-L3 integrated evidence。

本実験は Issue close の根拠としては使わない。
