---
id: "IMPLEXP-Rf1118RemovalPositivePath01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 removal positive path harness 実験記録"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-removal-positive-path.md"
  verifies:
    - "docs/test-specs/rf1118-removal-positive-path.md"
metadata:
  issue: 1118
---

# rf#1118 removal positive path harness 実験記録

## 実験環境

- OS: Windows 11 / x86_64（local harness verification）
- EXT-L3: GitHub-hosted `windows-2025` runner、workflow `virtual-audio-driver-probe.yml`
- 対象 branch: `test/1118-removal-positive-path`
- EXT-L3 target SHA: `a349fff3ec7db049b1d69881f51000e4f57e0c8e`

## Runtime Verification

### synthetic positive/negative selftest

`tools/virtual-audio-driver/Test-RemovalQuiescenceGate.ps1` を実行した。結果は Pass、12 cases / 0 failed。内訳は次を含む。

- positive ordered sequence: `gate_satisfied` / recreate allowed
- missing E1、missing E2、wrong order、different FDO、non-success status: いずれも not satisfied
- malformed/partial CSV: `observability_unsupported` / recreate blocked
- real-time unsupported から deferred decode への fallback: 同一 causal predicate で `gate_satisfied`
- real-time/deferred 双方 unavailable: `observability_unsupported` / `Unsupported` / recreate blocked
- handle-release schema positive: valid
- handle-release schema negative: timing 欠測を invalid として検出
- handle-release schema not-run: `attempted=false` を explicit に記録

evidence: `evidence/rf1118/removal-positive-path/local-removal-gate-selftest.json`

### PowerShell parser validation

対象 file は `Invoke-FaultCases.ps1`、`RvfRemovalQuiescence.psm1`、`RvfRemovalGateCapture.psm1`、`Test-RemovalQuiescenceGate.ps1`。parser error 0、exit code 0。

### canonical local verification

| command | exit code | result |
| --- | ---: | --- |
| PowerShell parser validation | 0 | Pass |
| `tools/virtual-audio-driver/Test-RemovalQuiescenceGate.ps1` | 0 | Pass |
| `mise run fmt-check` | 0 | Pass |
| `mise exec -- prek run` | 0 | Pass |

Rust 側 file は変更しなかったため `mise run check/lint/test ruviform-audio-device` は NotRun とする。workflow YAML は変更しなかったため actionlint 相当は NotApplicable。

### EXT-L3 run 47374667605

manual branch run を 1 本実行し、foreground `gh run watch 47374667605 --repo scarecrow173/ruviform --exit-status` は exit code 0、workflow conclusion success だった。artifact は `virtual-audio-driver-probe-windows-2025-attempt-1`。

post-measurement handle-release phase は observed file と `during-disable` invalidation observation の後、lifecycle gate wait の前に実行された。AudioEndpointBuilder は 808.8 ms、Audiosrv は 518.464 ms、ともに `Running -> Running`、phase `overall_exit=0`、schema validation `valid=true` だった。

gate は weak terminal と same-FDO E1/E2 positive sequence を満たし `gate_satisfied` だった。

- FDO: `0XFFFF9A8B8D52EC60`
- E1: `AdapterGuardReleaseEnd RemainingInstances=0` at `2026-12-04T16:30:19.1761691Z`
- E2: `PcDispatchIrpReturn Minor=2 Status=STATUS_SUCCESS` at `2026-12-04T16:30:19.1765279Z`
- source: real-time CSV、real-time/deferred とも event loss 0

forensic timeline では、initial query removal は `audiodg.exe` に 3 回 veto された。test-owned stream destroy は 16:30:16/17、service restart は 16:30:18.899 に始まり、successful removal round は 16:30:19.175 に始まった。E1/E2 はその約 1 ms 内に揃った。この時間相関は causal proof ではない。

positive sequence に従い recreate は成功した。`ROOT\MEDIA\0000`、bind OK、problem code 0、classification `start-not-busy-observed`、retry なしだった。endpoint surface は recovery poll 1 で audio pair 1、MIDI loopback present に回復した。capture reopen は re-enumerated `Ruviform Cable Output` で clean open-start-stop、callbacks 38 だった。

timestamp/xrun 非回帰は次のとおりである。

- os-endpoint-wiring: input/output regressions 0、effective 0、run metadata `pass`
- fault-case `xrun_probe`: Pass
- `capture-content-gap-input-negative`: Pass
- `capture-overflow-drop-input`: Fail。pre-slice run `47300558606` と result/detail が同一のため、この slice の regression ではなく既存 positive-oracle gap として分類する

cleanup は `leftovers=0`、`errors=0`、driver store/cert/consent/service cleanup が `ok` だった。

curated evidence: `evidence/rf1118/removal-positive-path/ext-l3-47374667605-summary.json`

## negative / Unsupported の分類

- `device_loss_audio` は typed stream invalidation が surface せず `Unsupported`、ただし capture reopen 自体は成功した。recovery failure ではなく invalidation observability gap である。
- disable stimulus は refused だったため remove-recreate fallbackを使用した。
- 2 本目の EXT-L3 run は NotRun。positive sequence、recreate、endpoint surface、capture reopen、timestamp/xrun 非回帰、cleanup が 1 本目で揃い、残りは timeout/observability failure ではなく分類済みの欠測であるため。

## 解釈

この slice は harness の positive-path measurement を成立させた。service restart は因果証拠でも製品 recovery contract でもないが、run evidence は OS audio service の残存参照仮説と整合する。overlap recreation、bounded recovery latency、typed invalidation observability は未確定のまま残る。
