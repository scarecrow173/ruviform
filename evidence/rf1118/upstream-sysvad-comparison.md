# rf#1118 upstream SysVAD bounded comparison evidence

Refs #1118

## この evidence の位置づけ

本書は upstream SysVAD bounded comparison slice の実装・診断・ローカル検証証跡である。provisioned EXT-L3 comparison の Pass 証拠ではない。manual workflow 実走は merge 後に Coordinator が行い、その run artifact が正式な EXT-L3 evidence になる。

現時点の comparison verdict は `NotRun` である。run 47067351248 は workflow 自体が success でも upstream driver build が成立せず、両 leg の provisioned artifact がそろっていない。workflow の success は absence-is-data 設計どおり evidence artifact が残ったことだけを意味し、close evidence ではない。

## run 47067351248 の失敗原因

run 47067351248（head SHA `f9985c4c28e57a499ebee5151b73ed1705ba24fc`）の `upstream-sysvad-state.json` は status `error`、detail `UPSTREAM_DRIVER_BUILD_FAILED`、driver-build stage exit 1 だった。保存した state は `run47067351248-upstream-sysvad-state.json`、build log は `run47067351248-stage-driver-build.txt` である。

build log では upstream source の compile と `TabletAudioSample.sys` の link/sign までは進み、失敗は次の 2 系統だった。

1. `INF verification exception: Unable to load DLL 'x86\InfVerif.dll'`
2. `x86\ApiValidator.exe` から呼ばれた `aitstatic` が exit 193（`ERROR_BAD_EXE_FORMAT`）

同じ run の RVF control leg は同じ runner で WDK install 後に driver build exit 0 だった。その log（`run47067351248-rvf-stage-wdk.txt`、`run47067351248-rvf-stage-driver-build.txt`）では、RVF 側が `MSBuild\Current\Bin\amd64\MSBuild.exe` を選んでいる。一方、failure 時点の upstream primitive は `vswhere -find 'MSBuild\**\Bin\MSBuild.exe'` の最初の候補をそのまま使う実装で、Visual Studio layout ではそれが 32-bit host の `Bin\MSBuild.exe` だった。

WDK 10.0.26100.6584 の layout を公式 NuGet package で確認した結果、`InfVerif.dll` と `ApiValidator.exe` は x64/arm64 用だけにあり、x86 用にはない。`WindowsDriver.Shared.Props` は `PROCESSOR_ARCHITECTURE` から `ApiValidator_Arch` / `ApiExtractor_Arch` を選ぶ。32-bit MSBuild host では x86 側が選ばれ、存在しない `x86\InfVerif.dll` と x64 binary を検査できない x86 側 validation path に入る。Microsoft の WDK known issues も x86 architecture の ApiValidator は x64 binary を検査できないと記録している。layout evidence は `wdk-10.0.26100.6584-toolchain-layout.txt` に記録した。

したがって原因は upstream source の不整合や WDK 未install ではなく、lane が x64 driver build に必要な 64-bit MSBuild host を選ばなかったことである。WDK install と Visual Studio toolset 自体は RVF leg が同一 runner で利用できていた。failure 時点の upstream state には選択した MSBuild path がなく、この診断を artifact だけから完結できない evidence gap もあった。

## 今回の lane 修正

`tools/virtual-audio-driver/Invoke-UpstreamSysVadComparison.ps1` を次のように修正した。

- Visual Studio の MSBuild候補から `Bin\amd64\MSBuild.exe` を優先選択する。
- 選択結果を `msbuild_host_arch` として判定し、amd64 以外しかない場合は build せず `wdk` stage `absent` / detail `WDK_TOOLCHAIN_INCOMPLETE` で止める。
- x64 `InfVerif.dll`、`ApiValidator.exe`、`aitstatic.exe` の存在を toolchain surface に数え、不足時も同じ fail-closed stage で止める。
- 選択した MSBuild path、host arch、toolset/header/lib/validation tool count を state JSON の `toolchain` に残す。
- `wil` submodule commit が state に空で残っていた artifact contract 違反を修正した。

外部 prebuilt binary は使っていない。upstream source build、ephemeral signing、install、cleanup の契約は変更していない。

## 実装済み artifact 経路

- `.github/workflows/upstream-sysvad-comparison.yml`: `workflow_dispatch` 専用、Windows Server 2025 x64、RVF control leg → upstream SysVAD leg → comparison merge の sequential lane。
- `tools/virtual-audio-driver/Invoke-RvfCpalControlLeg.ps1`: 既存 RVF provisioning primitive を使う control leg orchestrator。
- `tools/virtual-audio-driver/Invoke-UpstreamSysVadComparison.ps1`: upstream pinned source build/sign/install/probe/cleanup primitive。
- `tools/virtual-audio-driver/Compare-RvfUpstreamCpalArtifacts.ps1`: RVF/upstream summary/events から comparison JSON/Markdown を生成する照合器。
- `crates/ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs`: case subset、endpoint exact/hint selection、comparison leg metadata の診断入力。

upstream source は workflow 実行時に pinned commit `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` として job 内一時領域へ sparse checkout する。

## local smoke evidence

### upstream source acquisition

ローカルで workflow と同じ手順の clone/sparse checkout/submodule 初期化を一時領域へ実行した。結果は exit 0 で、upstream HEAD、`wil` submodule、必要 file の存在を確認した。生ログは `upstream-source-acquire-smoke.txt` である。これは source acquisition の確認であり、driver build の成功証拠ではない。

### environment guard

修正後の `Invoke-UpstreamSysVadComparison.ps1` を local Windows 11/非 admin 環境で実行した。結果は exit 1、environment stage `blocked` / detail `UNSUPPORTED_ENVIRONMENT` であり、driver store・証明書・devnode を変更せずに停止した。

- state: `local-environment-guard-state.json`
- log: `local-environment-guard.txt`

### MSBuild host selection

PowerShell AST で `Get-UscBuildSurface` だけを抽出し、local Visual Studio BuildTools layout に対して実行した。修正前の同じ smoke は `Bin\MSBuild.exe` を返して fail し、修正後は `Bin\amd64\MSBuild.exe` と `msbuild_host_arch=amd64` を返して pass した。結果は `msbuild-host-selection-smoke.txt` に記録した。local host には WDK kernel toolset がないため、この smoke は architecture selection の確認であり upstream build の成功証拠ではない。

### comparison merger smoke

synthetic summary/event artifact 3 case ずつで `Compare-RvfUpstreamCpalArtifacts.ps1` を実行した。両 leg そろった synthetic input では exit 0 / `comparison_status=Pass`、artifact 欠測 input では exit 1 / `NotRun` だった。synthetic input は実測 artifact ではなく、ここでの `Pass` は merger の artifact acquisition 判定だけを確認したものである。

## bounded case mapping

比較 case は `r01-control` / `r03-post8_47ms` / `r08-cpal-raw` の 3 本である。タスク上の `R08-idle-recovery` は既存 case matrix に存在しないため、観測を無制限化せず既存 R08 raw baseline `r08-cpal-raw` へ conservative mapping した。厳密な idle-recovery trigger 再現ではない。

## ローカル検証（canonical = mise）

| 検証 | 結果 |
| --- | --- |
| `mise run fmt-check` | exit 0 |
| `mise exec -- actionlint .github/workflows/upstream-sysvad-comparison.yml` | exit 0 |
| workflow YAML parse（Python `yaml.safe_load`） | exit 0 |
| PowerShell parser（pwsh）: `Invoke-UpstreamSysVadComparison.ps1` | parse ok |
| PowerShell parser（pwsh）: `Invoke-RvfCpalControlLeg.ps1` | parse ok |
| PowerShell parser（pwsh）: `Compare-RvfUpstreamCpalArtifacts.ps1` | parse ok |
| MSBuild host selection smoke | exit 0 |
| local environment guard smoke | exit 1 expected / `UNSUPPORTED_ENVIRONMENT` |

補助証拠として、Windows PowerShell 5.1 parser では既存の `Compare-RvfUpstreamCpalArtifacts.ps1` が PowerShell 7 構文差分により parse error となる。workflow の実行 shell は `pwsh` であり、canonical な parser 検査も `pwsh` で行った。

## merge後 provisioned run で確認すべき artifact/stage

merge後の manual workflow run では、少なくとも次を確認する必要がある。

1. upstream `wdk` stage が `ok` で、state JSON `toolchain.msbuild` が `Bin\amd64\MSBuild.exe`、`msbuild_host_arch` が `amd64`。
2. `driver-build` stage が `ok` で、`ComponentizedAudioSample.inf`、`tabletaudiosample.sys`、`keywordDetectorContosoAdapter.dll`、`sysvad.cat` の hash が state JSON に残る。
3. build/install/endpoint/probe が成立しない場合、state JSON の正確な stage（`wdk`、`driver-build`、`cert-sign`、`driver-install`、`endpoint-readiness`、`cpal-probe`）が `blocked` / `absent` / `error` として残る。
4. 両 leg の 3 case artifact がそろった場合だけ `rvf-upstream-comparison.json` が acquisition `Pass` になる。workflow success や state 存在だけを comparison Pass に読み替えない。

## 未実施 / NotRun / gap

- upstream SysVAD source build on GitHub-hosted runner: `NotRun`。merge後 manual workflow で実施。
- upstream SysVAD install/endpoint readiness/cleanup: `NotRun`。同上。
- RVF/upstream bounded 3 case 実測と comparison table: `NotRun`。両 leg artifact 未取得。
- Native WASAPI leg: `NotRun`。本 slice では acceptance に必須か、CPAL-only narrowing を受け入れるかを判断しない。Issue の RVF/Upstream × CPAL/Native 比較条件には gap が残る。
- xrun/device-loss fault 観測: `NotRun`。本 slice の非目標。

## close 判定への影響

本 slice は upstream comparison lane の build toolchain contract を修正したが、provisioned run 未実施のため closeout evaluation の upstream comparison verdict を `Pass` に変えない。merge後 run が完走すれば `rvf-upstream-comparison.json` に RVF/upstream 比較表と raw/adapter regression 判定が入る。build または provisioning が成立しない場合は state JSON の stage 単位 blocked/error/unsupported 情報が残る。
