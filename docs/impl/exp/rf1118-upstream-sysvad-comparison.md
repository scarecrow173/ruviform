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

本書記録時点では provisioned EXT-L3 comparison は `NotRun` である。初回 manual run 47067351248 は upstream driver build で失敗し、続く run 47101627957 では build/package まで進んだが signing tool architecture 不一致で `cert-sign` に失敗した。signing repair 後の provisioned run は merge 後に Coordinator が実行する。local Windows 11/非 admin 環境は upstream primitive の environment guard により `UNSUPPORTED_ENVIRONMENT` で blocked となることを確認した。

## 実施済みの実験

### upstream source/build 調査

upstream `microsoft/Windows-driver-samples` commit `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` を一時領域へ clone し、`audio/sysvad/sysvad.sln`、package project、`TabletAudioSample`、`EndpointsCommon`、APO project、`wil` submodule の構成を確認した。`ComponentizedAudioSample.inx` は `$ARCH$` / `$KMDFVERSION$` を持つ tokenized INF で、WDK package build が生成 INF/catalog を作る前提とした。

hardware id は `ROOT\sysvad_ComponentizedAudioSample`、catalog は `sysvad.cat`、必要 binary は `tabletaudiosample.sys` と `keywordDetectorContosoAdapter.dll` であることを upstream INF から確認した。なお当初「render friendly name は `SYSVAD Wave Speaker`」と記録したが、これは誤りだった。`SYSVAD Wave Speaker` は INF `AddInterface` section の wave interface friendly name（`SYSVAD.WaveSpeaker.szPname`）であり、MMDevice endpoint の friendly name ではない。MMDevice endpoint 名は OS audio endpoint builder が jack topology から `<jack 表示名> (<DeviceDesc>)` として生成する。

local host には Visual Studio BuildTools/MSBuild はあったが `WindowsKernelModeDriver10.0` toolset がなく、upstream build は MSB8020 で compiler へ到達しなかった。これは upstream source 不整合ではなく local toolchain 不足である。workflow は GitHub-hosted runner で WDK install を行う。

### run 47067351248 の build failure analysis

run 47067351248 では upstream source compile と `TabletAudioSample.sys` signing まで進んだが、`x86\InfVerif.dll` 欠損と x86 `ApiValidator.exe` 配下の `aitstatic` exit 193 で build が失敗した。WDK 10.0.26100.6584 の公式 package layout では `InfVerif.dll` と `ApiValidator.exe` は x64/arm64 用だけであり、props は MSBuild host の `PROCESSOR_ARCHITECTURE` で validation architecture を選ぶ。同一 runner で RVF leg は amd64 MSBuild host を使って driver build に成功したため、原因は lane が upstream build で 32-bit MSBuild host を選んだことと判定した。詳細と保存 artifact は `evidence/rf1118/upstream-sysvad-comparison.md` に記録した。

修正後は local Visual Studio BuildTools layout で `Get-UscBuildSurface` を抽出実行し、`MSBuild\Current\Bin\amd64\MSBuild.exe` と `msbuild_host_arch=amd64` が選ばれることを確認した。local host には kernel-mode WDK toolset がないため、upstream build そのものは未実施である。

### run 47101627957 の signing failure analysis

run 47101627957（head SHA `8cf9fee0db62a8282a72bfb60e794d19db5dea34`）では、`wdk` / `driver-build` / `package-stage` が `ok` となり、x64 host 選択の修正は provisioned runner で確認できた。一方、`cert-sign` stage は `SIGN_OR_VERIFY_FAILED exit_sum=6` で停止し、comparison は upstream leg 未取得のため `NotRun` のままだった。

保存した `stage-cert-sign.log` では、sign/verify の各起動が `Windows Kits\10\bin\10.0.26100.0\arm64\signtool.exe` に対する process start error だった。runner architecture は AMD64 であり、arm64 PE binary は起動できない。修正前の `Find-UscTool` を同じ WDK layout で抽出実行すると最初の候補として arm64 path を返した。したがって原因は certificate 作成や package 内容ではなく、tool resolution が architecture を見ずに enumeration 順の最初の候補を返したことである。

修正後は同じ local WDK layout で x64 `signtool.exe` が選択されることを確認した。synthetic candidate ordering では、arm64 が先でも x64 を優先すること、x64 がない場合だけ x86 を選ぶこと、arm64/unknown のみでは選択結果が null になることを確認した。結果は `signtool-host-selection-smoke.txt` に記録した。local では driver package への実署名は行っていない。

### run 47113914467 の endpoint readiness failure analysis

run 47113914467（merge SHA `1b6a03da5c00495383caeed1e4f3b7739d9efeb4`）では signing repair が provisioned runner で確認され、`wdk` / `driver-build` / `package-stage` / `cert-sign` / `driver-install` / cleanup がすべて `ok` まで進んだ。一方 `endpoint-readiness` は `UPSTREAM_RENDER_ENDPOINT_ABSENT` で blocked となり、comparison は upstream leg 不在で `NotRun` のままだった。

保存 artifact `upstream-sysvad-state.json` の endpoint 列挙では、active render endpoint として `SinkDescription Sample` / `SPDIF Interface` / `Headphones` / `Speakers`（いずれも suffix ` (Virtual Audio Device (WDM) - Tablet Sample)`）が見つかった。期待名 `SYSVAD Wave Speaker` の exact match は 0 件だった。`SYSVAD*` prefix filter も 0 件であり、これは endpoint が十分に現れてからの polling 後だったため、単純な startup timing 問題ではない。

pinned upstream source と package artifact の generated INF（UTF-16）を照合した結果、`SYSVAD Wave Speaker` は `SYSVAD.WaveSpeaker.szPname`、すなわち `AddInterface=%KSCATEGORY_RENDER%, %KSNAME_WaveSpeaker%, SYSVAD.I.WaveSpeaker` の interface friendly name であり、MMDevice endpoint 名ではないことが確定した。Windows の MMDevice endpoint 名は audio endpoint builder が `<jack 表示名> (<DeviceDesc>)` として生成し、`Speakers (Virtual Audio Device (WDM) - Tablet Sample)` という観測と一致する。speaker endpoint の topology は `EndpointsCommon/speakertoptable.h` の bridge pin jack description で `KSNODETYPE_SPEAKER` / `KSAUDIO_SPEAKER_STEREO` / `ePortConnIntegratedDevice` であり、`speakertopo.cpp` は `KSPROPERTY_JACK_DESCRIPTION` をサポートするため endpoint property `PKEY_AudioEndpoint_JackSubType` に反映される。INF `AddInterface` refstring は `WaveSpeaker` / `TopologySpeaker` で、MMDevice endpoint が直接使う wave filter interface reference path には `WaveSpeaker` が末尾に現れる。`TopologySpeaker` は同じ `ENDPOINT_MINIPAIR SpeakerMiniports` で paired される static contract である。

したがって run 47113914467 の原因は driver install/provisioning の欠陥ではなく、lane の期待名が upstream endpoint contract と一致していなかったことである。run 47131038717 ではさらに、MMDevice topology backlink を必須化した selection contract が誤りだったことを確認した。修正では名前の broad matching ではなく、render flow + jack subtype + WaveSpeaker wave interface refstring + parent devnode instance id + INF DeviceDesc suffix の合成で一意化し、解決した実 endpoint 名を probe へ渡す方式とした。

run 47131038717 artifact では、目的 `Speakers` endpoint が jack subtype `{DFF21CE1-F70F-11D0-B917-00A0C9223196}`、parent `{1}.ROOT\MEDIA\0000`、wave refstring 末尾 `wavespeaker` を持ち、topology backlink だけ null だった。Headphones/SPDIF も topology backlink null、HDMI だけ topologyhdmi backlink を持つ。upstream INF/source には MMDevice topology backlink を必須とする contract がなく、`SpeakerMiniports` が `WaveSpeaker`/`TopologySpeaker` を静的に pair 付けるため、null は provisioning failure ではない。artifact 照合は `evidence/rf1118/upstream-sysvad-comparison/endpoint-contract-recheck-run47131038717.txt`、synthetic selftest は `endpoint-selection-selftest.txt` に記録した。

### comparison merger smoke

synthetic summary/event artifact 3 case ずつを使い、`Compare-RvfUpstreamCpalArtifacts.ps1` を実行した。両 leg そろった入力では exit 0 / comparison status `Pass`、欠測入力では exit 1 / `NotRun` の Markdown/JSON が生成されることを確認した。`Pass` が artifact acquisition だけを意味することは generated Markdown にも明記されている。

### CPAL probe unit-level verification

追加した case subset と endpoint exact selection の unit testは `cpal_wasapi_clock_probe` test target 内で pass した。ignored EXT-L3 test本体は provisioned endpoint を必要とするため local では実行していない。

## 未実施と理由

- upstream SysVAD endpoint readiness/probe/comparison on provisioned runner after endpoint repair: `NotRun`。manual workflow は merge後に実行する。signing/install 自体は run 47113914467 で `ok` 確認済み。
- RVF/upstream 実測 comparison: `NotRun`。upstream leg の complete artifact がまだ存在しない。
- endpoint-readiness / driver install / cleanup の実測: `NotRun`。run 47101627957 は `cert-sign` で停止し、local では mutation を防ぐ guard により blocked。
- xrun/device-loss fault: `NotRun`。本 slice の非目標。

## 解釈 guard

将来 workflow が `Pass` になっても、それは両 leg の bounded artifact がそろったことだけを意味する。upstream で adapter regression が出なければ RVF driver defect と断定せず、upstream で出れば adapter 側 timestamp 合成が driver-independent である追加確認として扱う。topology/share mode/period の完全一致は保証しないため、差異は artifact limitation として読む。
