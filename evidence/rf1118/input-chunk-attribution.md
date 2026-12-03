---
id: "EVID-Rf1118InputChunkAttr01"
type: "evidence"
status: "proposed"
title: "rf#1118 input chunk timestamp attribution evidence"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  references:
    - "docs/specs/rf1118-input-chunk-attribution.md"
    - "docs/designs/rf1118-input-chunk-attribution.md"
    - "docs/test-specs/rf1118-input-chunk-attribution.md"
    - "docs/impl/ir/rf1118-input-chunk-attribution.md"
    - "docs/impl/exp/rf1118-input-chunk-attribution.md"
    - "evidence/rf1118/input-chunk-consumer-impact.svg"
metadata:
  issue: 1118
---

# rf#1118 input chunk timestamp attribution evidence

## evidence の意味境界

本書は input path の deterministic unit attribution evidence である。live input backend、provisioned audio path、Windows EXT-L3、upstream SysVAD、Issue close の証拠ではない。核心は、backend raw input timestamp が単調でも、ruviform adapter の split chunk timestamp synthesis だけで consumer-visible `callback` series が逆行し得ることである。Refs #1118。

production input semantics は変更していない。したがって、この evidence は修正後契約の acceptance evidence ではなく、現行契約の問題を再現する measured attribution である。

## deterministic input fixture

対象: `crates/ruviform-audio-device/src/stream.rs::tests::input_callback_state_close_backend_callbacks_can_reverse_consumer_callback`

固定条件: channels 2、capacity 480 frames、48 kHz、clock domain `MONOTONIC`、capture provenance `Carried`。fixture は CPAL/WASAPI 共通の `InputCallbackState` seam を使い、timestamp synthesis を backend failure なしに測る。`frame_position` は合成が進める値を区別するため `Some` を与える。

### backend raw input

| backend input | frames | raw callback ns | raw capture ns | raw frame position |
| --- | ---: | ---: | ---: | ---: |
| first | 1056 | 764,730,593,000 | 764,708,593,000 | 1000 |
| next | 480 | 764,740,812,800 | 764,730,593,000 | 2056 |

raw callback delta は +10,219,800 ns、raw capture delta は +22,000,000 ns、raw frame position delta は +1056 frames である。どちらの time series も単調であり、この fixture は driver/CPAL/WASAPI/QPC/device position の raw regression を含まない。

### consumer-visible output

| item | frames | callback ns | capture ns | frame position | provenance |
| --- | ---: | ---: | ---: | ---: | --- |
| 1 | 480 | 764,730,593,000 | 764,708,593,000 | 1000 | Carried |
| 2 | 480 | 764,740,593,000 | 764,718,593,000 | 1480 | Carried |
| 3 | 96 | 764,750,593,000 | 764,728,593,000 | 1960 | Carried |
| 4 | 480 | 764,740,812,800 | 764,730,593,000 | 2056 | Carried |

consumer frames series は `[480, 480, 96, 480]` である。item 3 から item 4 への callback delta は −9,780,200 ns であり、measured regression である。同じ fixture の capture delta は +2,000,000 ns であり、capture series と frame position series は単調である。

## classification

| 分類 | 判定 |
| --- | --- |
| first broken layer | ruviform adapter の `chunk_input_timestamp_info` / split chunk synthesis |
| cause | backend invocation instant である `callback` に media frame offset を加算する |
| trigger candidate | 大きな backend input buffer の分割に続き、最終 chunk の合成 offset より小さい間隔で次 backend callback が来る |
| propagated effect | consumer-visible callback ordering regression。diagnostics や callback ordering oracle の誤判定に伝播し得る |
| capture regression | deterministic fixture では Not observed。live backend では No measured regression |
| production correction | 必要方向はあるが、この slice では Deferred |

`capture` は media timing なので、chunk 先頭へ進むこと自体は構造的に妥当である。連続 capture position を反映する raw input では、1056-frame packet の内部 offset +20 ms のあと、次 packet が +22 ms に来るため逆行しない。raw capture 差が最終 chunk offset を下回れば逆行し得るが、その条件を live input backend で測定していない。したがって「input では逆行しない」とは記録しない。記録できるのは、fixture で callback regression を確認し、capture regression は確認しなかったことである。

## provenance evidence

fixture では 4 件とも capture provenance が `Carried` のままである。これは現行契約を正しく pin するが、provenance 意味上は緊張がある。item 1 は backend raw frame 0 の capture を写しているが、item 2/3 は adapter が frame offset と sample rate から合成した値である。現行実装はこの区別を provenance に反映しない。

この事実は、ただちに consumer impact を証明するものではない。production 修正方向を決める判断材料であり、公開契約変更は後続 slice で扱う。

## canonical verification

| command | exit | result |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-device` | 0 | Pass |
| `mise run lint ruviform-audio-device` | 0 | Pass |
| `mise run test ruviform-audio-device` | 0 | Pass。unit 90、mock integration 16、doctest 6。対象 attribution test pass |

vendored CPAL の既存 dead-code / unused warning は残るが、本 slice の変更ではない。修正も抑制もしていない。lint は `-D warnings` lane として exit 0 であり、これら vendored warning で失敗しない現行 repo 契約に従う。

## consumer impact evidence

静的画像: [input-chunk-consumer-impact.svg](./input-chunk-consumer-impact.svg)

Synvelis input production は `frame_position` を優先し、position がない場合だけ capture stamp を placement seed / continuity validation に使う。fixture が確認した `callback` regression は、この公開契約に従う sample placement の主経路へ直接入らない。一方、CPAL no-position path や position 非報告 backend では capture stamp validation が重要であり、capture synthesis の provenance が backend measured か adapter derived かを区別できない点は consumer の信頼判断に関係する。

live capture stamp regression、CPAL no-position integration impact、EXT-L3 input evidence は NotRun である。この slice の deterministic unit evidence を live input attribution として使ってはいけない。

## fact / inference / unresolved

### Fact

- 現行 input adapter は nonzero offset chunk の `callback` と `capture` へ同じ frame-time offset を加算し、`frame_position` を進め、provenance を変えない。
- monotonic raw backend input に対し、consumer-visible `callback` series が −9,780,200 ns 逆行した。
- 同じ fixture では consumer-visible `capture` series と `frame_position` series は単調だった。
- 上記 canonical verification は exit 0 だった。

### Inference

- callback regression の原因は adapter が invocation instant と media timing を混同した合成を行うことである。
- capture offset 合成は media timing として方向性を持つが、nonzero offset chunk を `Carried` のまま返す現行契約は provenance の意味を曇らせる。
- production 修正が必要な最小方向は、`callback` を backend invocation instant のまま共有し、`capture`/`frame_position` だけを進め、合成 capture provenance を正直に表すことである。

### Unresolved

- live input backend で consumer capture regression が発生するか: No measured regression / NotRun。
- CPAL no-position path で Synvelis input production が fail-stop する頻度: Unsupported。本 slice は static impact のみ。
- upstream SysVAD との比較: NotRun。
- production input contract correction: Deferred。

## 後続に必要な evidence

- production 修正案に対する deterministic oracle。分割 chunk の `callback` 同値を regression とせず、`capture`/`frame_position` の media progression を確認する。
- position 非報告 backend を模した integration fixture。capture stamp validation が派生 capture をどう扱うかを確認する。
- live input backend または provisioned EXT-L3 lane での capture timestamp jitter/margin 測定。
