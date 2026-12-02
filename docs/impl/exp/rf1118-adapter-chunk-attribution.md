---
id: "IMPLEXP-Rf1118AdapterChunkAttribution01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 adapter chunk timestamp attribution 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-adapter-chunk-attribution.md"
  references:
    - "docs/impl/ir/rf1118-adapter-chunk-attribution.md"
    - "evidence/rf1118/adapter-chunk-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 adapter chunk timestamp attribution 実験記録

## 実験の範囲

本書は Issue `scarecrow173/ruviform#1118` の diagnostic/attribution slice で得られた実験結果と解釈を記録する。production 修正効果の検証ではない。対象は output path の adapter chunk timestamp synthesis、CPAL/WASAPI raw 系列との対応付け、旧 artifact の pattern correlation である。

## 決定的単体テスト

`mise run test ruviform-audio-device` は exit 0 で、`stream::tests::output_callback_state_close_backend_callbacks_can_reverse_chunk_timestamps` が pass した。

テストでは backend raw callback input が monotonic であることを確認した上で、1056 frames → 480 frames の backend callback列を与えた。consumer 観測は frames `[480, 480, 96, 480]`、callback timestamps `[764718593000, 764728593000, 764738593000, 764728812800]` ns で、最後の delta は `-9780200` ns だった。この結果は現行診断挙動の pin であり、production semantics を変えない。

## run 46988650530 の直接対応付け

provenance は artifact `15663388268`、digest `sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016`、head `00df0933ac1c60b84d361c015a4fe043965a3d37` である。

### r01-control

process 1 は write window `0..1056`、requested 1056、padding 0、available 1056 で、CPAL raw callback は `764718593000` ns だった。adapter は同一 write window を idx 0/1/2 に分割し、callback timestamp を +0/+10/+20ms 進めた。process 2 は write window `1056..1536`、requested 480、CPAL raw callback `764728812800` ns で、adapter idx 3 は CPAL raw callback と一致した。

| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |
| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 1 | 0..1056 | 1056 | 764718593000 | 0 | 480/0 | 764718593000 | none | 0 |
| 1 | 0..1056 | 1056 | 764718593000 | 1 | 480/480 | 764728593000 | 75200 | 10000000 |
| 1 | 0..1056 | 1056 | 764718593000 | 2 | 96/960 | 764738593000 | 55500 | 20000000 |
| 2 | 1056..1536 | 480 | 764728812800 | 3 | 480/1056 | 764728812800 | 10075500 | 0 |

adapter idx 3 の callback delta は `-9780200` ns だった。supply frame correlation は complete 120、frame mismatch 0、cursor mismatch 0、missing 0、unconsumed 0 だった。

### r03-post8_47ms

startup でも r01 と同形の split/close-callback regression が見られ、idx 3 の delta は `-10872200` ns だった。さらに injection 後の process 32 で同型が発生した。process 32 は write window `15456..16512`、requested 1056、padding 0、available 1056、CPAL raw callback `772449556300` ns で、adapter idx 33/34/35 は +0/+10/+20ms だった。idx 33 の host delta は前回 callback から `34673600` ns、同一 backend callback 内の idx 34/35 はそれぞれ `42400` ns / `36900` ns だった。process 33 は write window `16512..16992`、requested 480、CPAL raw callback `772458602300` ns で、adapter idx 36 は raw callback と一致し、直前 idx 35 から `-10954000` ns 逆行した。

| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |
| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 32 | 15456..16512 | 1056 | 772449556300 | 33 | 480/15456 | 772449556300 | 34673600 | 0 |
| 32 | 15456..16512 | 1056 | 772449556300 | 34 | 480/15936 | 772459556300 | 42400 | 10000000 |
| 32 | 15456..16512 | 1056 | 772449556300 | 35 | 96/16416 | 772469556300 | 36900 | 20000000 |
| 33 | 16512..16992 | 480 | 772458602300 | 36 | 480/16512 | 772458602300 | 8960800 | 0 |

supply frame correlation は complete 118、frame mismatch 0、cursor mismatch 0、missing 0、unconsumed 0 だった。

### layer 別 regression 件数

| case | CPAL callback | CPAL playback | raw QPC | stream position | device position | adapter callback | adapter playback |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| r01-control | 0 | 0 | 0 | 0 | 0 | 1 | 0 |
| r03-post8_47ms | 0 | 0 | 0 | 0 | 0 | 2 | 0 |

## 旧 artifact の pattern correlation

旧 artifact には CPAL write window がないため、直接証明ではない。次の 4 event は、正確な +10ms split delta、100µs 未満の split host interval、連続 supply cursor、+10ms 未満で正の next-base interval、観測 backstep = split → next の関係をすべて満たした。

| run | series | idx | base→split ns | split host interval ns | next-base ns | backstep ns |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 46712402863 | render-only baseline | 155 | 10000000 | 51300 | 8501900 | -1498100 |
| 46712402863 | render-only baseline | 285 | 10000000 | 53500 | 8505100 | -1494900 |
| 45952355037 | roundtrip output | 145 | 10000000 | 66100 | 8539300 | -1460700 |
| 45952355037 | roundtrip output | 201 | 10000000 | 54300 | 8518500 | -1481500 |

これらは adapter chunk split/close-callback pattern と強く相関するが、write window を伴う直接証拠ではない。旧 event をすべて確定済みと扱わず、Issue close 判定には pattern correlation の限定を残す。

## backward jump 幅の解釈

1056 frames / capacity 480 frames / 48 kHz では、1 backend callback が +0/+10/+20ms の 3 consumer callback に見える。最終 chunk の合成 callback は base +20ms である。次 backend callback が base から 10.2198ms 後に来る r01 では、delta は `10.2198ms - 20ms = -9.7802ms` となる。r03 process 32/33 では次 backend callback が base から 9.046ms 後なので、delta は `9.046ms - 20ms = -10.954ms` となる。

旧 artifact の約 -1.5ms は、+10ms split chunk に対して次 backend callback が base から約 8.5ms 後に到来する形と一致する。つまり幅の違いは clock 精度差ではなく、最終合成 chunk の offset と次 backend callback 到来時刻の相対関係で説明できる。ただし旧 artifact についてはこの解釈も pattern correlation の範囲に留める。

## 事実・推論・未解決

### 事実

- CPAL raw callback、CPAL playback、raw QPC、stream position、device position の regression は対象 case で 0 だった。
- adapter playback regression も 0 で、regression は adapter callback timestamp のみに現れた。
- write window、frame count、supply cursor の対応付けに mismatch / missing / unconsumed はなかった。
- 大きな backend write window 内で adapter callback は +0/+10/+20ms となり、次 write window では CPAL raw callback に一致した。
- 決定的単体テストは backend raw monotonic input から同型の consumer-visible backward jump を再現した。

### 推論

- 直接証拠は、対象 event について ruviform adapter の chunk timestamp synthesis を原因層として支持する。
- initial callback、drain、delayed wake は `padding_frames=0` / `available_frames=1056` の大きな backend callbackを誘発する条件であり、原因層そのものではない。trigger と cause は分ける。
- input path にも類似の合成構造があるが、これは構造上の推論・scope note であり、本 slice の measured evidence ではない。

### 未解決

- 旧 regression event の全件が同じ原因層だったか。
- chunk-start/media timing と backend invocation instant を公開契約でどう分離するか。
- consumer oracle を playback media timing と callback diagnostics に分けるか。
- input path に同型の実害があるか。
- production 修正後に oracle をどう再評価するか。

本実験は production 修正、症状隠蔽、consumer oracle 緩和、Issue close の根拠としては使わない。
