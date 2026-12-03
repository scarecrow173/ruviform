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
| final EXT-L3 2 run | merge 後 workflow | provisioned runner | - | NotRun（Coordinator が merge SHA で実行） |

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

## 残余証拠

- upstream SysVAD build: Deferred
- xrun/device-loss fault 観測: Deferred
- capture provenance 再分類: Deferred
- consumer evidence: Deferred
- docs index 更新: Coordinator 統合時
- Issue close: 本 slice では行わない

## 解釈

本 slice は live input backend の production 意味論を変えず、roundtrip input leg の観測粒度を output leg と揃えた。CPAL 型の非報告 backend に対しては、`None` を偽装しない integration evidence が追加された。最終的な hardware-backed 判定は merge SHA の EXT-L3 2 run に残る。
