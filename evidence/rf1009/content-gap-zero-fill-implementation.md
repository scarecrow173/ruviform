---
title: "rf#1009 content-gap zero-fill implementation evidence"
status: draft
created: 2026-12-01
updated: 2026-12-01
issue: 1009
---

# content-gap zero-fill implementation evidence

## 対象

- branch: `fix/1009-content-gap-zero-fill`
- base: `f4d1334ef22af7b9781b27166c763512e8b1f44c`（fetch 後の `origin/main` と一致）
- OS: Microsoft Windows（local worker）
- 本 evidence は content gap negative-control implementation slice の記録であり、positive overflow remediation、AC3 全体、final capability matrix/runbook、Issue close の証拠ではない。

## 実装 contract

- schema は `rf1009-xrun-case/v1` additive 拡張。positive は `authoritative_unit="notification-completion"` と `start_packet`/`packet_count`、negative は `authoritative_unit="capture-frame"` と `start_frame`/`frame_count` を持ち、反対側 unit は null。packet↔frame の暗黙換算なし。
- registry は `REG_QWORD` の `RvfXrunStartFrame`/`RvfXrunFrameCount`。上限は `start_frame <= 2^40-1`、`1 <= frame_count <= 2^20`。不正値・型不一致・scenario mismatch は fail-closed に disabled。
- driver は stream 作成時 snapshot、PASSIVE_LEVEL allocation 時にだけ `frame * nBlockAlign` で byte range を導出する。non-notification `AllocateAudioBuffer` と notification allocation で同じ frame quantum semantics。RT path には frame→byte 変換、allocation、floating point、新規 lock、registry access を追加していない。
- diagnostic `0x100B` は unit、reason、block align、64bit frame start/count を保持する。`0x100A` は byte rangeと authoritative unit を区別する。diagnostic は Pass oracle ではない。
- harness の measurement window は notification 10ms 推測をやめ、capture sample rate に対する integer ceiling division で frame end timeを計算する。negative oracle（sample gap 検出、typed Xrun=0、ClockDiscontinuity=0、forward gap=0、stream 継続）は緩めていない。

## local verification lane

| lane | exit | verdict | 要点 |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | rustfmt check pass |
| `mise run check ruviform-audio-device` | 0 | Pass | cargo check pass |
| `mise run lint ruviform-audio-device` | 0 | Pass | clippy `-D warnings` pass |
| `mise run test ruviform-audio-device` | 0 | Pass | 85 unit + integration/doctest pass。default feature では virtual_endpoint は 0 test |
| `mise run lint-audio-real-input` | 0 | Pass | real-device feature 込み clippy pass |
| `mise run test -- ruviform-audio-device --features real-device --test virtual_endpoint xrun -- --test-threads=1` | 0 | Pass | xrun filter 18 pass、3 ignored。新規 frame parse/schema/measurement testを含む |
| `mise run test-rt` | 0 | Pass | RT filter tests pass |
| `mise run build-vaudio-driver` | 1 | NotRun/Unsupported（local environment） | MSBuild は存在するが `WindowsKernelModeDriver10.0` toolset 不在。driver 製品の Fail とは区別する |
| `pwsh -File tools/virtual-audio-driver/Invoke-XrunCases.ps1 -Os windows-2025 -ValidateOnly` | 0 | Pass（static only） | packet/frame validation、registry surface、0x100A/0x100B decode、schema/cleanup vocabulary の synthetic fixture pass |
| `mise run test-ci-daily` | 0 | Pass | 113 tests pass |
| `mise run test-ci-tracker` | 0 | Pass | 108 tests pass |
| `mise exec -- prek run --all-files` | 0 | Pass | whitespace/YAML/TOML/BOM/private-key/actionlint hooks pass |
| branch-ref provisioned workflow | 後述 | 後述 | 後述 |

## RT invariant review

- 変更した RT-adjacent 実行系は既存 `WriteBytes` の byte-position zero-fill に依存し、本 slice は RT path に新規 allocation、floating point、frame→byte conversion、registry access、unbounded loop、新規 lock を追加していない。
- frame→byte conversion と overflow/range validation は `DeriveXrunFrameZeroRange` に閉じ、allocation path（PASSIVE_LEVEL）からだけ呼ぶ。
- `TimerNotifyRT` の positive overflow notification suppression semantics は変更していない。

## provisioned evidence

後述。workflow success と case verdict は混同しない。positive case が Fail のままなら contract 上成立しない既知結果として正直に記録し、Unsupported への再定義や oracle 緩和はしない。

## 設計との差異・残件

- positive overflow remediation direction は未解決の Coordinator escalation のまま。
- final capability matrix/runbook、docs index、AC3 全体の判定、Issue close は本 slice 外。
- local driver build は toolset 不在のため compile evidence にならない。provisioned workflow の driver build を別証拠として記録する。
