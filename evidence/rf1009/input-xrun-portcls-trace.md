# Issue #1009 input xrun PortCls/WMI/ETW trace 観測証跡

## 目的と範囲

本書は `test/1009-input-xrun-portcls-trace` の input xrun observability/cause-isolation slice を記録する。対象 Issue は `scarecrow173/ruviform#1009`、実施者は Orca worker、OS は local canonical lane が Windows、provisioned lane が windows-2025 である。本 slice は Issue #1009 を close せず、typed Xrun/forward frame-position gap/ClockDiscontinuity/negative sample gap の oracle を緩めていない。

## provisioned run

| run | attempt | head SHA | 用途 | workflow conclusion |
| --- | ---: | --- | --- | --- |
| `46302077768` | 1 | `752e0f721f8fbe21de3e83448a600ed2b6bf7ec7` | event-class GUID capture の初回実測（歴史的証跡） | success（case Pass ではない） |
| `46303033896` | 1 | `99af45374c7c746dad667eb44197afb2c9282558` | parent trace control GUID 修正後の測定（BinaryEventData decode 修正前のため歴史的証跡） | success（case Pass ではない） |
| `46307782111` | 1 | `49f55690a37f16d1425cf07d2c28fee7a8f04294` | BinaryEventData decode 修正を含む最終 controller head の本測定 | success（case Pass ではない） |

run `46302077768` では `PortCls_AudioEngine`/`PortCls_Position` の event-class GUID だけを enable していた。XML には candidate event がなく、この run だけでは driver 非 emission と capture 不成立を区別できなかった。root\wmi `RegisteredGuids` で parent `PortClsEvent` `{9502CBC6-AA74-4eff-BA91-D9329BCCE758}` が Trace Control Guid、子 class が Event Guid と確認したため、control GUID を enable する修正を行い run `46303033896` を実走した。

run `46303033896` は control GUID capture の成立を示したが、workflow 内 decode は tracerpt `-lr` が opaque WMI payload を出力する `<BinaryEventData>` container をまだ scan していなかった。その decode 修正を含む head `49f55690a37f16d1425cf07d2c28fee7a8f04294` で run `46307782111` attempt 1 を foreground `workflow_dispatch` し直した。workflow は 8m40s で successし、provisioning、driver build、xrun cases、fault cases、cleanup、artifact upload が完走した。workflow success は case Pass ではない。

run `46307782111` では session 開始後の `RegisteredGuids` が control GUID `active=True enabled=True type=0 logger=32 flags=4294967295 level=255` を示し、AudioEngine event GUID は `active=True enabled=False type=3` のままだった。ETL/XML に PortCls_Position 907-908件・PortCls_AudioEngine 13件が現れ、`EventsLost=0`、`BuffersLost=0`、decode status は両case `decoded` / summary `ihv-events-decoded` だった。session stop は成功、delete は stop 済み session に対する best-effort のため `Data Collector Set was not found` を記録した。ETL binary と driver binary/certificate は commit していない。

## case result（workflow status と分離）

run `46307782111` attempt 1 の結果である。workflow/job success は driver build と測定完走の evidence であり、AC3 Pass ではない。positive/negative とも Fail を Fail のまま記録する。

| case | verdict | 主な counter/detail |
| --- | --- | --- |
| `capture-overflow-drop-input` | **Fail** | detail `positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero`。typed xrun 0、ClockDiscontinuity 0、stream invalidation 0、backend error 0、forward gap 0/max gap 0、input callbacks 299、output callbacks 302、registry applied=true、cleanup `cleared` |
| `capture-content-gap-input-negative` | **Fail** | detail `negative-control-oracle-not-met:sample-gap-missing`。typed xrun 0、ClockDiscontinuity 0、stream invalidation 0、backend error 0、forward gap 0、sample gap false、input callbacks 298、output callbacks 303、registry applied=true、cleanup `cleared` |

## decode diagnostics と IHV event

run `46307782111` では workflow 内 decode が `<BinaryEventData>` を scan し、post-run corrected decode を必要とせず `ihv-events-decoded` になった。run `46303033896` の `*-decode-corrected.json` は、BinaryEventData 修正前の workflow decodeを補正した歴史的 derivative として残す。

| case | events_total | payload containers | `0x1001` snapshot | その他 IHV event |
| --- | ---: | ---: | --- | --- |
| positive `capture-overflow-drop-input` | 940 | 936 | あり。qwords: subtype `0x60`, event `0x1001`, pinFacts `0x30101`, scenarioFacts `0x100001403`（target=1, deviceType=3, pin=1, scenario=1,start=20,count=3） | `0x1002`-`0x1005` なし |
| negative `capture-content-gap-input-negative` | 941 | 937 | あり。qwords: subtype `0x60`, event `0x1001`, pinFacts `0x30101`, scenarioFacts `0x200001403`（target=1, deviceType=3, pin=1, scenario=2,start=20,count=3） | `0x1002`-`0x1005` なし |

payload layout は既存 driver の `WriteEtwEvent(eMINIPORT_IHV_DEFINED, eventId, data2, data3, context)` に対応し、event id/payload意味は変更していない。RT path は変更しなかったため allocation-free/bounded/no floating point invariant は既存実装のまま維持した。driver source・harness sourceの変更は不要と判断し、AC4 は変更なしの static review として記録する。

## H1-H4/H6 判定

run `46307782111` attempt 1 を最終 controller head の evidence として判定する。古い run `46303033896` の corrected decode と同じ結果であるが、ここでは workflow 内 decode済みの最新 run を根拠に使う。

| 仮説 | 判定 | 根拠 |
| --- | --- | --- |
| H1 registry/snapshot/load timing | **reject** | registry applied/readback/cleanup に加え、`0x1001` scenarioFacts が positive `0x100001403` / negative `0x200001403` で stream snapshot へ入った。 |
| H2 target pin mismatch | **reject** | 両caseの pinFacts `0x30101` は target bit=1、deviceType=3、pin=1。target pin 判定は成立。 |
| H3 suppression window/completion index | **confirm** | positive で target/scenario は正しいが `0x1003` suppression transition が 0 件。capture は control GUID enabled・EventsLost 0・他 PortCls event ありで成立したため、suppression transition 未成立側で観測が切れる。 |
| H4 suppression が OS packet skip を生まない | **unresolved** | suppression transition 自体がないため OS packet skip の有無を評価できない。`0x1005` 不在を H4 confirm の証拠にしない。 |
| H6 zero-fill/detector alignment | **unresolved** | negative で `0x1004` zero-fill boundary が 0 件。detector 不整合とは確定できず、scenario application/zero-fill未到達側を示唆する。 |

H5 adapter mapping defect は既存調査どおり否定を維持し、H7 provider 選定不一致は本 slice の直接対象として修正した。残留リスクは、suppression/completion index が進まない理由、および `0x1002` zero range が stream buffer allocation時に現れない理由の切り分けである。

## artifact inventory

GitHub artifact が正本であり、以下は検収用抜粋である。ETL binary、driver binary、certificate は commitしていない。`artifact-inventory.json` は同 directory の commit対象抜粋に対する sha256 inventory であり、表内の `artifact-inventory.json` 行は inventory ファイル自身の hash、以降の行は inventory 内容である。

### `run46302077768-attempt1`

| file | bytes | sha256 |
| --- | ---: | --- |
| `artifact-inventory.json` | 3053 | `0cb082c193653848bf45fa2c700337ff00570b9e847c4f7b7aaa363716378310` |
| `rf1009-xrun-case-capture-content-gap-input-negative-windows-2025.json` | 4752 | `5b1acdedcb1b551a73a180c1304418003571a7d17f52ddccc161f15a8dc90756` |
| `rf1009-xrun-case-capture-overflow-drop-input-windows-2025.json` | 4760 | `2cbe45fa6ad6023047d95b57ecdb9194e32f306ff2d0ad5dd84ee38d1ba879ec` |
| `rf1009-xrun-cases-windows-2025.json` | 9967 | `d53cb6f88baad008aad2240b5ab824c3cd50c21ce86ff0e7eb3f04ec84ef9aad` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.json` | 656 | `68d558dad05b265a9bd22c41587b7711e21d8fe296182e779eb08cb86210f69f` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.txt` | 440 | `68d7789dc7258487e0a25d8fa02d58dd96effc2aa22d691ecd86ad29e6bdab80` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-provider-file.txt` | 110 | `35960f56d040de399a7553514a20783094ffd77261503f7ba76c3a225b6b2554` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-providers.txt` | 54941 | `fc10f4c195490141d5bd39b967b93aba9f365dd9a921e9a918c09060980db4be` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace.xml` | 3361 | `6b3bc58d4c2b1805444d8a3bbd635563a07c87cb76229633a9bc4cd0346d78f8` |
| `xrun-capture-content-gap-input-negative-windows-2025.result.json` | 30520 | `aa7382db13a6ec449f8ace6588ecd2eac5de1096598676cff608c90afa9e241c` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.json` | 656 | `baa5557b99e61b5fe4937a369d6977ffcc01308651474e9ef7eb3be25a4412b3` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.txt` | 440 | `68d7789dc7258487e0a25d8fa02d58dd96effc2aa22d691ecd86ad29e6bdab80` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-provider-file.txt` | 110 | `35960f56d040de399a7553514a20783094ffd77261503f7ba76c3a225b6b2554` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-providers.txt` | 54829 | `06a9b98632f462a4c61626348af2ea4f1d3778074c795dfa6088ed58f54d8952` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace.xml` | 3343 | `62c07b6828802cba036a8bc41f98a51caa17a77550abe8e55a16f13775e81bf2` |
| `xrun-capture-overflow-drop-input-windows-2025.result.json` | 29436 | `2e8d77db12dfd8be7bff63587b92838c56f7452d3641ba4cc7f5e5108b583f35` |
| `xrun-controller-windows-2025.txt` | 3941 | `8115b37ec0451ad4dfa31d88eb109a76ef64d81d5ced2704fec931d6a4441205` |

### `run46303033896-attempt1`

| file | bytes | sha256 |
| --- | ---: | --- |
| `artifact-inventory.json` | 3473 | `f76ee906c7ebfa3c248343978b8d58bc437448997eccf9bb69054c205764d039` |
| `rf1009-xrun-case-capture-content-gap-input-negative-windows-2025.json` | 5418 | `ca99953ac7a1c330cf35bfb6d498445ff72bb92466859b348a8609b53a8a63f4` |
| `rf1009-xrun-case-capture-overflow-drop-input-windows-2025.json` | 5426 | `497b9ce8a2e2a419d926010a0d9c7c78c2361d4854d164d83ff7c945934ae9ba` |
| `rf1009-xrun-cases-windows-2025.json` | 11355 | `9f8dba5b2e72716eb4db4eec6371e130573173d954581b8a890c49e593377a96` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode-corrected.json` | 567 | `6d1e9717b932acb980f145eae33e7dc38772f3a512168693d933d32932fe0dfd` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.json` | 840 | `b38af4f4ab2333b836b803879f5454ad3d5add84b9aef083d2ed35b148759ec5` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.txt` | 563 | `dcfaf5e03b2550a566a5b51659277530f8cb18c73d3f5ec27bd62600980c69a9` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-provider-file.txt` | 198 | `7f333b403ee39263ac0578f2dc70f49a826d5a3be3ae031ffecb2a2003a62cdf` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-providers.txt` | 55861 | `aff0817abe7dd10794688270769cc73342c70a46d7cd4b2ea5dade656e2503b2` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace.xml` | 784900 | `b38e2624b67d40796988b0e4a77e3c5fa3c50a801ce8c9f443672fd36b71d019` |
| `xrun-capture-content-gap-input-negative-windows-2025.result.json` | 29754 | `fc8607f730a8695df7584d14cbe1e2a4c983686a63a0b9abd487ac93a45ad6ee` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode-corrected.json` | 560 | `65632f94bdbcd3a9473ff2adcaa54ba1406a9c3f04f277ca45cb67ba5157f17a` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.json` | 840 | `82835a47ed4a9b3c21fe0266791b798875aeb0e90a9297e59482ba4a5dd60851` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.txt` | 563 | `04f5320e2993afbba395cf77dc324b0b91003aab821b5509685f0e35307294bb` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-provider-file.txt` | 198 | `7f333b403ee39263ac0578f2dc70f49a826d5a3be3ae031ffecb2a2003a62cdf` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-providers.txt` | 55749 | `e1b498ca8297a19adc5b7b72df654f0cb789d6f0d26732f6ca98003c949998eb` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace.xml` | 783596 | `5712f7b928872cda5b5df1d12c9385b0dd79fba825960c0db1f99b7630955b9b` |
| `xrun-capture-overflow-drop-input-windows-2025.result.json` | 30833 | `8b4833d73641a477227426a7e9b6ba50863b1868025e1c5138898903c1d3ad47` |
| `xrun-controller-windows-2025.txt` | 3975 | `c01af4df4c18750d54e210879feda4ba6981e0aa185163d8480b926196dd0092` |

### `run46307782111-attempt1`

| file | bytes | sha256 |
| --- | ---: | --- |
| `artifact-inventory.json` | 3060 | `018abf93923b9a191ae5fd20fb547a392507df6ca285414d2d55d1eb75b2126b` |
| `rf1009-xrun-case-capture-content-gap-input-negative-windows-2025.json` | 5352 | `88b9fd231febc9e4e346a990507a5cb3fee10fd8503e8ef0a05fe05da292f390` |
| `rf1009-xrun-case-capture-overflow-drop-input-windows-2025.json` | 5360 | `612609fe34b5c20d07d88bbb18900683071999a3bc0a52076ec9429ffef1847b` |
| `rf1009-xrun-cases-windows-2025.json` | 11223 | `ed16d5b886e71672a57af69950da2ef10f4d8ce706d231566c46929a658b5132` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.json` | 1099 | `fdf1024beb854ff07cbca8fe4050862252bba787ec0a6b08bb80a8d30d9e0aaa` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-decode.txt` | 673 | `45540f35b37a1aab9f97c0fe21942a4954424974349a727b4702d1ef361a45e6` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-provider-file.txt` | 198 | `7f333b403ee39263ac0578f2dc70f49a826d5a3be3ae031ffecb2a2003a62cdf` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace-providers.txt` | 55861 | `cb31b2fe2e3e1991cf802753f0f6136159f8742bac4d36aa600d8a59c383bc19` |
| `xrun-capture-content-gap-input-negative-windows-2025-driver-trace.xml` | 785068 | `4b3d165522a7472020e1284818dd0d7d05eae72aa5cb625870347580d4401c9a` |
| `xrun-capture-content-gap-input-negative-windows-2025.result.json` | 30697 | `210b0e93decdf373386197d2b3421242de697340b5dd9d454f98e1561c153618` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.json` | 1099 | `081ebac42890a9deb6843a977f4f7b6362599477339f2f7ba627f19308dfacf5` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-decode.txt` | 673 | `33378fdaa412c71c1cf41d135705f3344e8d6f8d422e9527d7a21c427edb0c51` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-provider-file.txt` | 198 | `7f333b403ee39263ac0578f2dc70f49a826d5a3be3ae031ffecb2a2003a62cdf` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace-providers.txt` | 55749 | `9de1ce06ea42ce70a234a9eb29391ba25651ba82a33ed35c568705f181eb80ac` |
| `xrun-capture-overflow-drop-input-windows-2025-driver-trace.xml` | 783852 | `44096651460ace2a51109b5fef3156dcf8045fe3974e236d0a70e5a554117102` |
| `xrun-capture-overflow-drop-input-windows-2025.result.json` | 31397 | `ddb576ca092c5e58df483d032c96ed4f4247a429ac4e1cfba3e7723d00cd8a53` |
| `xrun-controller-windows-2025.txt` | 3927 | `daa79e4769c1568ac701fd32f530e81b5af3e97d7704062598989dcad3104046` |

## pstack Verification

- Runtime Verification: **Done**。実施 laneは下記「検証記録」のとおり。canonical lane、xrun filter lane、RT/CI補助 lane、controller static validation、prek、provisioned workflow run `46307782111` attempt 1 を実施した。provisioned case verdict は positive/negative とも Failであり、Passへ読み替えていない。
- Formal Verification: **NotApplicable**。本 slice は test controller、design/runbook、evidenceの observability sliceであり、production invariant/proof targetを変更しない。新たな形式検証対象や proof obligation は追加していない。
- pstack session subagent review: **NotRun**。Coordinator 指定により direct session で作業したため、pstack session subagent review は実行していない。NotRunをPassとみなさない。

## 検証記録

local OS は worker の Windows 環境。canonical lane結果: `mise run fmt-check`=0、`mise run check ruviform-audio-device`=0、`mise run lint ruviform-audio-device`=0、`mise run test ruviform-audio-device`=0、`mise run lint-audio-real-input`=0、`mise run test -- ruviform-audio-device --features real-device --test virtual_endpoint xrun -- --test-threads=1`=0（14 passed/3 ignored/9 filtered out; provisioned runtime Passではない）、`mise run test-rt`=0、`mise run test-ci-daily`=0、`mise run test-ci-tracker`=0。controller `ValidateOnly`=0。`mise run build-vaudio-driver` は driver source unchanged のため NotApplicable（provisioned workflow 側で driver build stage は実走）。`actionlint` は workflow unchanged のため NotApplicable。`prek run --all-files` は artifact copy 正規化後に exit 0 を確認し、最終コミット前にも再実行する。

rf#1034 lease paths（`common.cpp`、`common.h`、`adapter.cpp`、`WmiControlProbe.*`）、`.github/workflows/**`、docs index、root `Cargo.toml`、`Cargo.lock` は変更していない。docs index は Coordinator が統合時に整備する。次 slice の残件は、suppression/completion index未到達の driver 内部原因、zero range/boundary未到達の切り分け、必要なら case redesign または driver redesign の判断である。PortCls 標準 capture では少なくとも `0x1001` payload を取得できたため、現時点で driver-owned WMI diagnostic surface への escalation は必須ではない。
