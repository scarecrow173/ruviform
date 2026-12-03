---
id: "IMPLEXP-Rf1118UpstreamSysvadComparison01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 upstream SysVAD bounded comparison 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-upstream-sysvad-comparison.md"
  references:
    - "docs/impl/ir/rf1118-upstream-sysvad-comparison.md"
    - "evidence/rf1118/upstream-sysvad-comparison.md"
metadata:
  issue: 1118
---

# rf#1118 upstream SysVAD bounded comparison 実験記録

## 実験状態

本书记録時点では provisioned EXT-L3 comparison は `NotRun` である。初回 manual run 47067351248 は artifact を残したが upstream driver build が失敗し、comparison は成立しなかった。失敗原因を修正した後の成功 run は merge 後に Coordinator が実行する。local Windows 11/非 admin 環境は upstream primitive の environment guard により `UNSUPPORTED_ENVIRONMENT` で blocked となることを確認した。

## 実施済みの実験

### upstream source/build 調査

upstream `microsoft/Windows-driver-samples` commit `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` を一時領域へ clone し、`audio/sysvad/sysvad.sln`、package project、`TabletAudioSample`、`EndpointsCommon`、APO project、`wil` submodule の構成を確認した。`ComponentizedAudioSample.inx` は `$ARCH$` / `$KMDFVERSION$` を持つ tokenized INF で、WDK package build が生成 INF/catalog を作る前提とした。

hardware id は `ROOT\sysvad_ComponentizedAudioSample`、render friendly name は `SYSVAD Wave Speaker`、catalog は `sysvad.cat`、必要 binary は `tabletaudiosample.sys` と `keywordDetectorContosoAdapter.dll` であることを upstream INF から確認した。

local host には Visual Studio BuildTools/MSBuild はあったが `WindowsKernelModeDriver10.0` toolset がなく、upstream build は MSB8020 で compiler へ到達しなかった。これは upstream source 不整合ではなく local toolchain 不足である。workflow は GitHub-hosted runner で WDK install を行う。

### run 47067351248 の build failure analysis

run 47067351248 では upstream source compile と `TabletAudioSample.sys` signing まで進んだが、`x86\InfVerif.dll` 欠損と x86 `ApiValidator.exe` 配下の `aitstatic` exit 193 で build が失敗した。WDK 10.0.26100.6584 の公式 package layout では `InfVerif.dll` と `ApiValidator.exe` は x64/arm64 用だけであり、props は MSBuild host の `PROCESSOR_ARCHITECTURE` で validation architecture を選ぶ。同一 runner で RVF leg は amd64 MSBuild host を使って driver build に成功したため、原因は lane が upstream build で 32-bit MSBuild host を選んだことと判定した。詳細と保存 artifact は `evidence/rf1118/upstream-sysvad-comparison.md` に記録した。

修正後は local Visual Studio BuildTools layout で `Get-UscBuildSurface` を抽出実行し、`MSBuild\Current\Bin\amd64\MSBuild.exe` と `msbuild_host_arch=amd64` が選ばれることを確認した。local host には kernel-mode WDK toolset がないため、upstream build そのものは未実施である。

### comparison merger smoke

synthetic summary/event artifact 3 case ずつを使い、`Compare-RvfUpstreamCpalArtifacts.ps1` を実行した。両 leg そろった入力では exit 0 / comparison status `Pass`、欠測入力では exit 1 / `NotRun` の Markdown/JSON が生成されることを確認した。`Pass` が artifact acquisition だけを意味することは generated Markdown にも明記されている。

### CPAL probe unit-level verification

追加した case subset と endpoint exact selection の unit testは `cpal_wasapi_clock_probe` test target 内で pass した。ignored EXT-L3 test本体は provisioned endpoint を必要とするため local では実行していない。

## 未実施と理由

- upstream SysVAD source build on provisioned runner after repair: `NotRun`。manual workflow は merge後に実行する。
- RVF/upstream 実測 comparison: `NotRun`。両 leg artifact はまだ存在しない。
- endpoint-readiness / driver install / cleanup の実測: `NotRun`。local mutationを防ぐ guard により local では blocked。
- xrun/device-loss fault: `NotRun`。本 slice の非目標。

## 解釈 guard

将来 workflow が `Pass` になっても、それは両 leg の bounded artifact がそろったことだけを意味する。upstream で adapter regression が出なければ RVF driver defect と断定せず、upstream で出れば adapter 側 timestamp 合成が driver-independent である追加確認として扱う。topology/share mode/period の完全一致は保証しないため、差異は artifact limitation として読む。
