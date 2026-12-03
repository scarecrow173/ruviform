---
id: "EVIDENCE-Rf1118InputLiveAttribution01"
type: "evidence"
status: "proposed"
title: "rf#1118 input live attribution evidence"
created: "2026-12-03"
updated: "2026-12-03"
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


## 残余証拠

- upstream SysVAD build: Deferred
- xrun/device-loss fault 観測: Unsupported
- capture provenance 再分類: Deferred
- consumer evidence: Deferred
- 3OS OS-L1 CI evidence: NotRun（`7937f6962e29c20724fcfa288d081b6cf7d12d1d` に対する Full CI は未実施）
- Issue close: 本 slice では行わない

## 解釈

本 slice は live input backend の production 意味論を変えず、roundtrip input leg の観測粒度を output leg と揃えた。CPAL 型の非報告 backend に対しては、`None` を偽装しない integration evidence が追加された。merge SHA の EXT-L3 2 run で input live attribution を確認した。残る close 判定は upstream SysVAD comparison の要否、xrun/device-loss の Unsupported 受入、3OS/consumer evidence である。
