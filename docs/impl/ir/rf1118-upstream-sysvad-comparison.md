---
id: "IMPLIR-Rf1118UpstreamSysvadComparison01"
type: "impl-ir"
status: "proposed"
title: "rf#1118 upstream SysVAD bounded comparison 実装記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/designs/rf1118-upstream-sysvad-comparison.md"
  references:
    - "docs/test-specs/rf1118-upstream-sysvad-comparison.md"
    - "evidence/rf1118/upstream-sysvad-comparison.md"
metadata:
  issue: 1118
---

# rf#1118 upstream SysVAD bounded comparison 実装記録

## 変更内容

### workflow

`.github/workflows/upstream-sysvad-comparison.yml` を追加した。`workflow_dispatch` 専用、Windows Server 2025 x64 1 leg、timeout 120 分である。処理順は次のとおり。

1. Rust toolchain/cache restore。
2. `Invoke-RvfCpalControlLeg.ps1` による RVF control leg。
3. `Invoke-UpstreamSysVadComparison.ps1` による upstream SysVAD leg。
4. `Compare-RvfUpstreamCpalArtifacts.ps1` による comparison JSON/Markdown 生成。
5. `if: always()` の artifact upload。

required CI gate へは接続していない。primitive exit 2 だけを workflow adapter 側の contract violation として扱い、観測不能や driver install 失敗は evidence として完走する。

### RVF control leg

`tools/virtual-audio-driver/Invoke-RvfCpalControlLeg.ps1` を追加した。既存 provision/unprovision primitive を使い、RVF endpoint 上で 3 case の CPAL probe を実行する。終了時は必ず unprovision を呼び、provision state/evidence/copied artifact count を `rf1118-rvf-cpal-control-leg/v1` state に残す。

### upstream SysVAD leg

`tools/virtual-audio-driver/Invoke-UpstreamSysVadComparison.ps1` を追加した。pinned upstream commit sparse checkout、WDK surface 確認、upstream solution build、package staging、ephemeral signing、driver store staging、root-enumerated devnode、endpoint readiness、CPAL probe、cleanup を state machine として記録する。state schema は `upstream-sysvad-comparison/v1`。

script は GitHub-hosted Windows Server 2025 x64 admin ephemeral runner 以外で blocked となる。local dry-run では driver store・証明書・devnode を変更しない。cleanup は mutation があった場合だけ audio service restart を行う。

初回 manual run 47067351248 では、upstream leg が Visual Studio の 32-bit `MSBuild\Current\Bin\MSBuild.exe` を選び、WDK 10.0.26100 に存在しない x86 `InfVerif.dll` / x86 validation path を参照して `UPSTREAM_DRIVER_BUILD_FAILED` となった。これを受けて build surface discovery を修正し、`Bin\amd64\MSBuild.exe` を優先選択する。選択した MSBuild path、`msbuild_host_arch`、kernel toolset/header/library、x64/x86 validation tool count を `toolchain` object として state JSON に残す。amd64 host または x64 validation tool がない場合は driver-build へ進まず、`wdk` stage `absent` / detail `WDK_TOOLCHAIN_INCOMPLETE` で終了する。validation tool を無効化する回避策は採用していない。あわせて `wil` submodule commit を state JSON へ正しく記録する修正を行った。

続く manual run 47101627957 では `wdk`、`driver-build`、`package-stage` が `ok` まで進み、`cert-sign` で停止した。artifact の `stage-cert-sign.log` は x64 runner 上で `Windows Kits\10\bin\10.0.26100.0\arm64\signtool.exe` を起動し、sign/verify とも `not a valid application for this OS platform` で process start に失敗していた。原因は `Find-UscTool` が PATH と WDK layout から見つけた最初の path を architecture なしに返していたことである。修正では候補を `{ path, machine }` として表し、PE machine type を読んで x64/x86/arm64/unknown を分類する。x64 を優先し、x64 がない場合だけ x86 を x64 host compatible fallback として選ぶ。選択不能時は `cert-sign` stage `absent` のまま停止し、candidate 無しを `SIGNTOOL_ABSENT`、arm64/unknown のみを `SIGNTOOL_HOST_COMPATIBLE_ABSENT` として区別する。成功時は `signtool_machine` と選択 path を stage detail に残す。

### CPAL probe 拡張

`crates/ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs` に診断実行時入力を追加した。

- `RF1118_CPAL_CASES`
- `RF1118_OUTPUT_ENDPOINT_NAME`
- `RF1118_OUTPUT_ENDPOINT_HINTS`
- `RF1118_COMPARISON_DRIVER_KIND`

未設定時の default は従来の 14 case/virtual-name hints のままである。未知 case label は fail-closed とし、upstream comparison 用に `r01-control,r03-post8_47ms,r08-cpal-raw` を選択できる。endpoint exact name の unit test と bounded subset の unit testを追加した。

### comparison merger

`tools/virtual-audio-driver/Compare-RvfUpstreamCpalArtifacts.ps1` を追加した。両 leg の summary/event artifact から write-window、raw/adapter regression、position/padding/call ordering を抽出し、`rf1118-rvf-upstream-cpal-comparison/v1` JSON と Markdown 比較表を生成する。片側欠測では `NotRun` を返す。

## Native WASAPI leg の実装

比較 workflow から両 primitive に `-IncludeNative` を渡す。既存 controller は比較時に endpoint ID と leg 専用出力先を受け取り、既存 Native probe の R01、R03、R08-native を実行する。Native の実行状態は各 primitive の `native` に残す。`Compare-RvfUpstreamAudioArtifacts.ps1` は既存 CPAL 比較とは独立に 4 leg の取得可否を判定する。

## 変更しなかったもの

- production timestamp 契約、production adapter 実装。
- RVF driver production 実装と既存 provisioning primitive。
- CPAL/vendor 実装。
- 外部 prebuilt binary の commit/download。
- docs index、Issue close、consumer repository。
- xrun/device-loss fault 観測拡張。

## 実装上の注意

`R08-idle-recovery` は既存 matrix に存在しないため、新しい無制限観測を作らず `r08-cpal-raw` に mapping した。このことは state JSON、spec、evidence に明記した。

upstream SysVAD の base INF は speaker/headphone/SPDIF 等の複数 render endpoint を公開し、`SYSVAD Wave Speaker` は wave interface の friendly name であって MMDevice endpoint 名ではない。run 47113914467 で endpoint-readiness が `UPSTREAM_RENDER_ENDPOINT_ABSENT` となった直接原因は、この INF friendly name を OS endpoint 名と誤認して exact match したことだった。実際の MMDevice endpoint 名は OS endpoint builder が jack topology から生成し、`Speakers (Virtual Audio Device (WDM) - Tablet Sample)` のように `<jack 名> (<DeviceDesc>)` となる。run 47131038717 では、目的 speaker endpoint が jack subtype・`WaveSpeaker` wave interface refstring・parent devnode・DeviceDesc suffix を満たしながら MMDevice topology backlink だけ null だった。upstream source では `ENDPOINT_MINIPAIR SpeakerMiniports` が `TopologySpeaker` と `WaveSpeaker` を同じ pair に置き、topology backlink は endpoint selection contract ではないと確認したため、selection は render flow・jack subtype（`KSNODETYPE_SPEAKER`）・wave interface refstring（`WaveSpeaker`）・parent devnode instance id・INF `DeviceDesc` suffix で一意化する。topology backlink は informational evidence として残すが必須にしない。APO extension INF は install しない。選択ロジックは `Select-UscSpeakerEndpoint` に集約し、`-SelfTest` で synthetic case（valid/run 47131038717 artifact shape/artifact render set/localized prefix/旧 friendly name 拒否/headphone 拒否/capture direction 拒否/wrong parent 拒否/duplicate ambiguous）を local で検証できる。

## 検証記録の所在

ローカル検証と provisioned EXT-L3 の run/対象 SHA は [比較 evidence](../../../evidence/rf1118/upstream-sysvad-comparison.md) を参照。
