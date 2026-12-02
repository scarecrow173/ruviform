---
id: "EVID-Rf1118AdapterChunkAttribution01"
type: "evidence"
status: "proposed"
title: "rf#1118 adapter chunk timestamp attribution evidence index"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  references:
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
    - "docs/test-specs/rf1118-adapter-chunk-attribution.md"
    - "docs/impl/exp/rf1118-adapter-chunk-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 adapter chunk timestamp attribution evidence index

## この evidence の意味境界

本書は Issue `scarecrow173/ruviform#1118` の adapter chunk timestamp attribution diagnostic slice における人間向け evidence index である。production 修正、consumer oracle 変更、Issue close の証拠ではない。核心は、CPAL/WASAPI raw 系列に regression がない一方で、adapter が large backend callback を chunk 分割した際に synthesized callback timestamp だけが逆行する直接対応付けである。

## provenance

| run | artifact id | artifact digest | head SHA | evidence の性質 |
| ---: | ---: | --- | --- | --- |
| 46988650530 | 15663388268 | sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016 | 00df0933ac1c60b84d361c015a4fe043965a3d37 | CPAL write window を含む直接対応付け |
| 46712402863 | 15521628871 | sha256:eeb2ee6c0b1bf9090984c63487f64985786cfad04654178022f6810da9dc622e | 6f77f3df55caae62a4175ba47562dfe613411e7c | write window なしの pattern correlation |
| 45952355037 | 15177014850 | sha256:2043f3653ba95c76e6af4c28a8ab7acb38d61f745bb2256cc23df0ecbfc44931 | d2b7397494880c4bbfae14dac0b85278de456408 | write window なしの pattern correlation |

## evidence files

- machine-readable: `adapter-chunk-attribution/adapter-chunk-attribution.json`
- CPAL raw / adapter correspondence: `adapter-chunk-attribution/run46988650530-correlation.md`
- old artifact pattern correlation: `adapter-chunk-attribution/old-run-correlation.md`
- analyzer: `analyze_adapter_chunk_attribution.py`

## deterministic unit test

`crates/ruviform-audio-device/src/stream.rs::tests::output_callback_state_close_backend_callbacks_can_reverse_chunk_timestamps` は、monotonic な backend raw callback input に対し、consumer observations を frames `[480, 480, 96, 480]`、callback timestamps `[764718593000, 764728593000, 764738593000, 764728812800]` ns、delta `-9780200` ns と pin する。`mise run test ruviform-audio-device` exit 0 で pass を確認した。このテストは backward jump を禁止せず、production semantics を変更しない。

## run 46988650530 key table: r01-control

| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |
| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 1 | 0..1056 | 1056 | 764718593000 | 0 | 480/0 | 764718593000 | none | 0 |
| 1 | 0..1056 | 1056 | 764718593000 | 1 | 480/480 | 764728593000 | 75200 | 10000000 |
| 1 | 0..1056 | 1056 | 764718593000 | 2 | 96/960 | 764738593000 | 55500 | 20000000 |
| 2 | 1056..1536 | 480 | 764728812800 | 3 | 480/1056 | 764728812800 | 10075500 | 0 |

adapter idx 3 regression delta: `-9780200` ns。supply frame correlation: complete 120、frame mismatch 0、cursor mismatch 0、missing 0、unconsumed 0。

## run 46988650530 key table: r03-post8_47ms injection 後

startup でも同形があり、idx 3 regression delta は `-10872200` ns。injection 後は process 32/33 で次を観測した。

| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |
| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 32 | 15456..16512 | 1056 | 772449556300 | 33 | 480/15456 | 772449556300 | 34673600 | 0 |
| 32 | 15456..16512 | 1056 | 772449556300 | 34 | 480/15936 | 772459556300 | 42400 | 10000000 |
| 32 | 15456..16512 | 1056 | 772449556300 | 35 | 96/16416 | 772469556300 | 36900 | 20000000 |
| 33 | 16512..16992 | 480 | 772458602300 | 36 | 480/16512 | 772458602300 | 8960800 | 0 |

adapter idx 36 regression delta: `-10954000` ns。supply frame correlation: complete 118、frame mismatch 0、cursor mismatch 0、missing 0、unconsumed 0。

## layer 別 regression 件数

| case | CPAL callback | CPAL playback | raw QPC | stream position | device position | adapter callback | adapter playback |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| r01-control | 0 | 0 | 0 | 0 | 0 | 1 | 0 |
| r03-post8_47ms | 0 | 0 | 0 | 0 | 0 | 2 | 0 |

## old artifact key table

旧 artifact には CPAL write window がないため、以下は直接証明ではなく pattern correlation である。4 件とも正確な +10ms split delta、100µs 未満の split host interval、連続 supply cursor、+10ms 未満で正の next-base interval、observed backstep = split → next を満たした。

| run | series | idx | base→split ns | split host interval ns | next-base ns | backstep ns |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 46712402863 | render-only baseline | 155 | 10000000 | 51300 | 8501900 | -1498100 |
| 46712402863 | render-only baseline | 285 | 10000000 | 53500 | 8505100 | -1494900 |
| 45952355037 | roundtrip output | 145 | 10000000 | 66100 | 8539300 | -1460700 |
| 45952355037 | roundtrip output | 201 | 10000000 | 54300 | 8518500 | -1481500 |

## 読み方

- fact layer: CPAL raw callback/playback、raw QPC、stream position、device position に regression がなく、write window/cursor correlation が完全で、adapter callback timestamp だけが逆行した。
- inference: これらの対象 event では ruviform adapter chunk timestamp synthesis が原因層と支持される。initial/drain/delayed wake は large backend callback の inducing condition であり、cause layer と混同しない。
- backward jump 幅: 旧 -1.5ms は +10ms split chunk に対し次 backend callback が base から約 8.5ms 後に来る形、新規 -9.8/-10.9ms は 1056-frame split の最終 +20ms chunk に対し次 backend callback がより近い形と一致する。旧 event への適用は pattern correlation の範囲に留める。
- input path にも類似の合成構造があるが、本 slice に measured evidence はない。
