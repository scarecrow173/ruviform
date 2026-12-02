# run 46988650530 CPAL raw / adapter correspondence

Artifact `15663388268` (`sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016`)、head `00df0933ac1c60b84d361c015a4fe043965a3d37`。CPAL raw callback/playback/raw QPC/stream position/device position regression は両 case で 0。

## r01-control

| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |
| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 1 | 0..1056 | 1056 | 764718593000 | 0 | 480/0 | 764718593000 | none | 0 |
| 1 | 0..1056 | 1056 | 764718593000 | 1 | 480/480 | 764728593000 | 75200 | 10000000 |
| 1 | 0..1056 | 1056 | 764718593000 | 2 | 96/960 | 764738593000 | 55500 | 20000000 |
| 2 | 1056..1536 | 480 | 764728812800 | 3 | 480/1056 | 764728812800 | 10075500 | 0 |

| regression adapter idx | delta ns | related CPAL processes |
| ---: | ---: | --- |
| 3 | -9780200 | 1, 2 |

supply frame correlation: complete=120, frame mismatches=0, cursor mismatches=0, missing=0, unconsumed=0。

## r03-post8_47ms

| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |
| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 1 | 0..1056 | 1056 | 772114999500 | 0 | 480/0 | 772114999500 | none | 0 |
| 1 | 0..1056 | 1056 | 772114999500 | 1 | 480/480 | 772124999500 | 42600 | 10000000 |
| 1 | 0..1056 | 1056 | 772114999500 | 2 | 96/960 | 772134999500 | 37000 | 20000000 |
| 2 | 1056..1536 | 480 | 772124127300 | 3 | 480/1056 | 772124127300 | 9046600 | 0 |
| 32 | 15456..16512 | 1056 | 772449556300 | 33 | 480/15456 | 772449556300 | 34673600 | 0 |
| 32 | 15456..16512 | 1056 | 772449556300 | 34 | 480/15936 | 772459556300 | 42400 | 10000000 |
| 32 | 15456..16512 | 1056 | 772449556300 | 35 | 96/16416 | 772469556300 | 36900 | 20000000 |
| 33 | 16512..16992 | 480 | 772458602300 | 36 | 480/16512 | 772458602300 | 8960800 | 0 |

| regression adapter idx | delta ns | related CPAL processes |
| ---: | ---: | --- |
| 3 | -10872200 | 1, 2 |
| 36 | -10954000 | 32, 33 |

supply frame correlation: complete=118, frame mismatches=0, cursor mismatches=0, missing=0, unconsumed=0。
