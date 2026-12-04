---
id: "TESTSPEC-Rf1118RemovalPositivePath01"
type: "test-spec"
status: "proposed"
title: "rf#1118 removal positive path harness テスト仕様"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-removal-positive-path.md"
  implements:
    - "docs/designs/rf1118-removal-positive-path.md"
metadata:
  issue: 1118
---

# rf#1118 removal positive path harness テスト仕様

## 検証レベルと判定語彙

PowerShell parser validation、synthetic selftest、fmt/prek は OS-L1 相当の harness verification とする。provisioned virtual audio driver が必要な evidence は EXT-L3 とし、`virtual-audio-driver-probe.yml` manual branch run だけを canonical とする。service restart の `overall_exit`、gate timeout、recreate blocked は製品 Pass/Fail ではない。case verdict は従来どおり Pass/Fail/NotRun/Unsupported を使う。

## テストケース

| ID | レベル | 目的 | 判定 |
| --- | --- | --- | --- |
| powershell-parser | OS-L1 | 変更した harness/module/selftest が PowerShell parser error を持たないこと | parser error 0、exit code 0 |
| gate-positive-synthetic | OS-L1 | same-FDO E1→E2 synthetic CSV が `gate_satisfied` と recreate allowed になること | selftest case Pass |
| gate-negative-synthetic | OS-L1 | missing E1/E2、wrong order、different FDO、non-success、malformed CSV、observability unavailable が fail-closed であること | selftest case Pass |
| handle-release-schema-positive | OS-L1 | attempted service restart phase object が schema valid になること | validator `valid=true`、missing facts 0 |
| handle-release-schema-negative | OS-L1 | timing 欠測などが schema invalid として explicit に残ること | validator `valid=false`、missing fact あり |
| handle-release-schema-notrun | OS-L1 | phase 未実行が `attempted=false` と non-causal flag で記録されること | validator `valid=true` |
| fmt-prek | OS-L1 | formatting hook と prek hook が Pass すること | exit code 0 |
| ext-l3-handle-release | EXT-L3 | positive/negative にかかわらず phase trigger、timing、service states、overall exit、non-causal flags が artifact に残ること | artifact field presence |
| ext-l3-positive-path | EXT-L3 | E1/E2 positive sequence が得られた場合だけ recreate、start classification、endpoint surface、capture reopen、timestamp/xrun 非回帰、cleanup を同一 run evidence で照合できること | artifact 間照合 |
| ext-l3-negative-classification | EXT-L3 | positive sequence が得られない場合に欠測境界（service/ETW/lifecycle/PnP）を分類できること | summary/json evidence |
| no-weakening-diff | OS-L1 | lifecycle gate、same-FDO/order/status、fail-closed recreate、production driver semantic、workflow YAML が変更されていないこと | diff inspection |

## canonical verification

- PowerShell parser validation: `Invoke-FaultCases.ps1`、`RvfRemovalQuiescence.psm1`、`RvfRemovalGateCapture.psm1`、`Test-RemovalQuiescenceGate.ps1`
- `tools/virtual-audio-driver/Test-RemovalQuiescenceGate.ps1`
- Windows `mise run fmt-check`
- `mise exec -- prek run`
- EXT-L3: `gh workflow run virtual-audio-driver-probe.yml --ref test/1118-removal-positive-path`、同時 1 本、foreground `gh run watch --exit-status`、最大 2 本

Rust 側ファイルは変更しないため `mise run check/lint/test ruviform-audio-device` は本 slice の必須検証に含めない。workflow YAML も変更しないため actionlint 相当は NotApplicable とする。

## EXT-L3 evidence 要件

各 run で少なくとも次を残す。

- 対象 SHA、run id、run attempt、artifact 名
- removal gate artifact schema version、trigger、weak terminal、lifecycle source/evaluation、verdict、recreate decision
- post-measurement handle-release phaseの trigger、timing、service state、overall exit、validation
- recreate begin/end、start busy classification（positive sequence 時のみ）
- endpoint surface re-enumeration、capture reopen、timestamp/xrun 非回帰、cleanup leftovers/errors
- 欠測分類と rerun 判断

## 非対象

driver production semantic、audio core/device production semantic、workflow YAML、consumer repository、timestamp 契約、docs index、Issue close は対象外。overlap recreation と bounded recovery latency の製品要求は未確定のままとする。
