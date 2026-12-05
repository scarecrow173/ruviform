---
id: "EVIDENCE-Rf1118InputLiveAttribution01"
type: "evidence"
status: "proposed"
title: "rf#1118 input live attribution evidence"
created: "2026-12-03"
updated: "2026-12-05"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-input-live-attribution.md"
  evidence-of:
    - "docs/impl/exp/rf1118-input-live-attribution.md"
metadata:
  issue: 1118
---

# rf#1118 input live attribution evidence

## 証拠の範囲

本ファイルは input live attribution slice の local deterministic evidence と、未実行の live evidence を分離する。統合受入の証拠は merge 後の対象 SHA に対する CI / EXT-L3 であり、Coordinator が収集する。

## Runtime Verification 証跡

| verification | command | OS | exit code | result |
| --- | --- | --- | ---: | --- |
| formatting | `mise run fmt-check` | Windows 11 x86_64 | 0 | Pass |
| audio-test check | `mise run check ruviform-audio-test` | Windows 11 x86_64 | 0 | Pass |
| audio-test lint | `mise run lint ruviform-audio-test` | Windows 11 x86_64 | 0 | Pass |
| audio-test tests | `mise run test ruviform-audio-test` | Windows 11 x86_64 | 0 | Pass |
| audio-device check | `mise run check ruviform-audio-device` | Windows 11 x86_64 | 0 | Pass |
| audio-device lint | `mise run lint ruviform-audio-device` | Windows 11 x86_64 | 0 | Pass |
| audio-device tests | `mise run test ruviform-audio-device` | Windows 11 x86_64 | 0 | Pass |
| workflow validation | actionlint 相当 | Windows 11 x86_64 | - | NotApplicable（workflow 未変更） |
| live input roundtrip | `audio_virtual_endpoint_round_trip` | Windows 11 x86_64 | - | NotRun（provisioned endpoint なし、test は ignored） |
| final EXT-L3 2 run | `virtual-audio-driver-probe` | windows-2025 provisioned runner | 0 | Pass（run `47046795838` / `47050204797`、SHA `7937f6962e29c20724fcfa288d081b6cf7d12d1d`） |

## input artifact 契約の固定

local unit lane が次の artifact shape を固定した。

- `roundtrip_input_timestamp_summary`: input callbacks、raw/effective regression、epoch、capture/frame position presence、overlap、bounded log counter
- `roundtrip_input_timestamp_event`: callback/capture/frame position/host monotonic/frames/epoch/interval/regression backstep
- `roundtrip_input_timestamp_regression_diag`: reference callback、backend/host two-step、frame position、capture latency/interval
- `roundtrip_input_timestamp_log`: bounded slots と overflow

strictly decreasing callback instant だけが regression である。repeat callback instant（delta=0）は regression でないことを `timestamp_classifier_treats_repeat_callback_instant_as_repeat_not_regression` が固定する。

## no-position integration fixture 証跡

`cpal_no_position_split_chunks_keep_none_boundaries_end_to_end` が fake backend → public input stream → bounded handoff consumer の経路で次を固定した。

- frames `[480, 480, 96, 480]`
- callback instants `[invocation, invocation, invocation, next_invocation]`
- capture instant は全 block で `None`
- frame position は全 block で `None`
- frame position の合成なし
- drop/starve/in-flight counter は 0

## provisioned EXT-L3 実走

merge 後 SHA `7937f6962e29c20724fcfa288d081b6cf7d12d1d` に対して `virtual-audio-driver-probe` を連続 2 回実行した。いずれも workflow は success で、stream-roundtrip、os-endpoint-wiring、native/CPAL probe、fault、cleanup の stage は `ok` だった。`xrun-cases` は rf#1009 positive overflow oracle が typed xrun を観測できず `error` であり、rf#1118 の timestamp 非回帰 evidence とは分離する。device-loss/xrun fault 観測は従来どおり `Unsupported` である。

| run | artifact zip SHA256 | input | output | native/CPAL | 判定 |
| --- | --- | --- | --- | --- | --- |
| `47046795838` | `269dbd293b9b71c4775c3af9519728627b587af2304327ecd30b2bdba12fcf5c` | 329 callbacks / 157,920 frames、raw/effective regressions 0、capture/frame_position present 329/329、strictly increasing | 332 callbacks、raw/effective/playback regressions 0 | native 14/14・CPAL 14/14、regression/error/overflow totals 0 | valid |
| `47050204797` | `6acc3aba0c50a49be7e4d4ac93cdacbb6ebb062f6cdfdda9ea6b48a3a3e0f524` | 329 callbacks / 157,920 frames、raw/effective regressions 0、capture/frame_position present 329/329、strictly increasing | 333 callbacks / 159,456 frames、raw/effective/playback regressions 0、exact repeat 4 件は backstep ではない | native 14/14・CPAL 14/14、regression/error/overflow totals 0 | valid |

input artifact は `roundtrip_input_timestamp_summary` 1 件と `roundtrip_input_timestamp_event` 329 件を両 run で取得した。callback、capture、frame_position、host timestamp は両 run で単調に進み、exact repeat も backstep もなかった。frame_position は +480 刻みだった。output 側でも raw/effective/playback regressions は 0 で、split delivery による exact repeat は regression としない契約どおりだった。


## 2026-12-05 pipeline_input typed-runtime fixture 追補

### 対象 SHA と EXT-L3 予算

- 対象コード SHA: `c4c35199852fbc5be9b1d0faf0966f9a392af545`（branch `test/1118-input-live-attribution`、base の `origin/main` は `cdabcbfd6316a840172f82b4421d6f1b91cea7b9`）
- 変更は test fixture と evidence のみであり、production timestamp/position behavior、clamp、synthesis、workflow、driver/CPAL、consumer の差分はない。
- EXT-L3 予算は同一コード SHA につき最大 2 本の連続 run、同時実行 1 本と事前に固定した。最初の run で probe 機構破損・artifact 欠損がなく照合可能だったため rerun は行わず、実使用は 1 本である。
- 本 evidence 追記後の commit は evidence-only commit であり、オーディオ経路・test 対象コードの検証 SHA を変更しない。merge 後 main SHA の CI / EXT-L3 は Coordinator 側の統合証拠として区別する。

### Runtime Verification（対象コード SHA）

| verification | command | OS | exit code | result |
| --- | --- | --- | ---: | --- |
| formatting rewrite | `mise run fmt` | Windows 11 x86_64 | 0 | Pass |
| formatting | `mise run fmt-check` | Windows 11 x86_64 | 0 | Pass |
| audio-test check | `mise run check ruviform-audio-test` | Windows 11 x86_64 | 0 | Pass |
| audio-test lint | `mise run lint ruviform-audio-test` | Windows 11 x86_64 | 0 | Pass |
| input pipeline tests | `mise run test ruviform-audio-test --test pipeline_input` | Windows 11 x86_64 | 0 | Pass（14 passed / 0 failed） |
| audio-test tests | `mise run test ruviform-audio-test` | Windows 11 x86_64 | 0 | Pass |
| os-endpoint wiring | `mise run test-os-endpoint-wiring` | Windows 11 x86_64 | 0 | NotRun（`NOT_PROVISIONED`。補助証拠として direct cargo `--nocapture` で baseline/audio/MIDI の 3 verdict がすべて NotRun であることを確認。Pass ではない） |
| EXT-L3 watch | `gh run watch 47454178837 --exit-status` | windows-2025 provisioned runner | 0 | Pass（workflow conclusion `success`、8m22s） |
| prek hooks | `mise exec -- prek run --files crates/ruviform-audio-test/tests/pipeline_input.rs evidence/rf1118/input-live-attribution.md evidence/rf1118/input-live-attribution/ext-l3-47454178837-analysis.json` | Windows 11 x86_64 | 0 | Pass（初回は生成 JSON の EOF/CRLF を hook が修正し、再実行で Pass） |

### pstack Verification 分類

- Runtime Verification: Pass。対象コード SHA `c4c35199852fbc5be9b1d0faf0966f9a392af545` に対し、canonical mise lane、focused/package test、provisioned EXT-L3 artifact 照合、prek を実行した。evidence-only commit は検証対象コードを変更しない。
- Formal Verification: NotRun。本 slice は test fixture と evidence の追加であり、formal model/proof artifact 対象の production semantics、wire codec/archive/structured document/PCM WAV 契約を変更しない。既存 test を formal proof とみなさない。
- pstack session subagent review: NotRun。Orca dispatch 指示が subagents/helper workers を task 要求時以外に使わない direct worker 実行を指定したため、独立 session subagent review は起動していない。NotRun を Pass とみなさない。

### pipeline_input fixture の追加契約

`no_position_split_chunks_keep_none_boundaries_through_typed_runtime` は、capture instant と frame position を報告できない input-only fake backend を production typed runtime 境界へ接続する。`crates/ruviform-audio-device/tests/mock_input_backend.rs` の既存 test が bounded handoff までを固定するのに対し、この fixture は `InputCapture` handoff から `input_writer` → `process` → `output_reader` までを通す。

固定した条件は次のとおりである。

- frames `[480, 480, 96, 480]`。最初の 3 delivery は 1 つの oversized backend packet の split chunk を模し、同一 callback instant を共有する。
- 全 block で `capture=None` が `None` のまま伝播し、callback instant や host clock で置換されない。
- 全 block で `frame_position=None` が `None` のまま伝播し、累積 frame 数から合成されない。
- PCM は logical position 0 から連続し、typed runtime 出力が独立 oracle の fixture PCM × gain と一致する。
- `delivered=4`、`starved/rejected_shape/overflow/recycle_dropped` はすべて 0。

### branch SHA の EXT-L3 実走と artifact 照合

`virtual-audio-driver-probe` を対象コード SHA `c4c35199852fbc5be9b1d0faf0966f9a392af545` で workflow_dispatch し、run `47454178837` を foreground watch した。run URL は https://github.com/scarecrow173/ruviform/actions/runs/47454178837、artifact download URL は https://api.github.com/repos/scarecrow173/ruviform/actions/artifacts/15904352499/zip、artifact は `virtual-audio-driver-probe-windows-2025-attempt-1`（artifact id `15904352499`）である。artifact zip は 242 entries、SHA256 `1450084b5320109b06fab5e774930df7013fa94d089c53fd8ac899b57fb0699c`、zip integrity test は `None`（欠損なし）だった。抽出した照合結果は `input-live-attribution/ext-l3-47454178837-analysis.json` に保存した。

| 照合項目 | 結果 |
| --- | --- |
| run identity | workflow success。os-endpoint metadata 3 件とも `level=ext-l3`、`environment_kind=virtual-os-endpoint`、repo/SHA は対象 SHA と一致 |
| input raw/effective regressions | `input_callbacks=329`、`input_frames=157920`、raw/effective regressions ともに 0 |
| input event rows | `roundtrip_input_timestamp_summary` 1 件、`roundtrip_input_timestamp_event` 329 件、event frames 合計 157920、log overflow 0、bounded slots 512 |
| input callback/capture/host/frame_position | 329/329 で capture・frame_position present。callback/capture/host/frame_position の逆行 0。frame_position delta は全 328 interval で +480 |
| input repeat/backstep | exact repeat 0、backstep 0、regression diagnostic 0 |
| input error/discontinuity | `input_errors=0`、`input_xruns=0`、`input_discontinuities=0`、`input_invalidated=0`、`input_backend_errors=0` |
| output raw/effective/playback regressions | `output_callbacks=332`、`output_frames=158976`、raw/effective/playback regressions すべて 0、`playback_some=332` |
| repeat callback 分類 | roundtrip output callback exact repeat 7、baseline output callback exact repeat 5。いずれも strictly decreasing ではなく regression/backstep 0 として分類され、playback 側の逆行も 0。input では exact repeat 0 |
| native WASAPI probe | 14/14 summary/event artifact。trigger status はすべて `burst`、raw/stream/device position regression、conditional regression、wait timeout、event overflow は合計 0 |
| CPAL WASAPI probe | 14/14 verdict Pass。raw/callback/playback/adapter regression、CPAL error、artifact overflow は合計 0 |
| driver provisioning/cleanup | endpoint pair と MIDI candidate を検出。provisioning、cleanup は `ok`、leftovers 0 |
| xrun/fault | roundtrip input/output counter では xrun/error 0。workflow の `xrun-cases` は `capture-overflow-drop-input=Fail`・negative case Pass で stage `error`、fault cases は device-loss `Unsupported` を含み stage `ok`。これらは rf#1118 input live attribution の timestamp 非回帰とは分離し、本 slice で修正済みとは扱わない |

### 解釈（2026-12-05 追補）

branch SHA の EXT-L3 は、input live backend で capture/frame_position が実際に報告される経路について、event row 欠測なし・regression 0・frame_position 進行を確認した。repeat callback instant は strictly decreasing でない限り regression としない既存 oracle 契約と一致し、output/baseline に現れた exact repeat は backstep に計上されていない。一方、typed runtime fixture は非報告 backend の `None` を隠蔽しない downstream 契約を固定するものであり、live backend が常に報告することを意味しない。xrun positive case と device-loss Unsupported は残件であり、本 slice の Pass evidence に含めない。

## 残余証拠

- upstream SysVAD build: Deferred
- xrun/device-loss fault 観測: Unsupported
- capture provenance 再分類: Deferred
- consumer evidence: Deferred
- 3OS OS-L1 CI evidence: NotRun（`7937f6962e29c20724fcfa288d081b6cf7d12d1d` と本 branch SHA `c4c35199852fbc5be9b1d0faf0966f9a392af545` のいずれに対しても Full CI は未実施。merge 後 main SHA の CI は Coordinator 側の統合証拠）
- Issue close: 本 slice では行わない

## 解釈

本 slice は live input backend の production 意味論を変えず、roundtrip input leg の観測粒度を output leg と揃えた。CPAL 型の非報告 backend に対しては、`None` を偽装しない integration evidence が bounded handoff と production typed runtime の両境界で追加された。merge SHA の EXT-L3 2 run と branch SHA の EXT-L3 1 run で input live attribution を確認した。残る close 判定は upstream SysVAD comparison の要否、xrun/device-loss の Unsupported 受入、3OS/consumer evidence である。
