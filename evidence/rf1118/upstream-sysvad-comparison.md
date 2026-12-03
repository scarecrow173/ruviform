# rf#1118 upstream SysVAD bounded comparison evidence

Refs #1118

## B-01 の比較条件

Windows Server 2025 x64 の同一 run で、RVF と pinned upstream SysVAD の各 render endpoint を使う。ドライバーを一つずつ provision し、その endpoint で CPAL と Native WASAPI を順に実行する。48 kHz、stereo、f32、要求 480 frames、各 1.2 s の観測を固定した。

| Case | CPAL | Native WASAPI | 注入 |
| --- | --- | --- | --- |
| R01 | `r01-control` | `r01-control` | なし |
| R03 | `r03-post8_47ms` | `r03-post8_47ms` | 初期 25 ms、post-burst 8.47 ms |
| R08 | `r08-cpal-raw` | `r08-native` | なし。各 API の raw baseline |

以前の [run 47139955001](https://github.com/scarecrow173/ruviform/actions/runs/47139955001) では、head SHA `9a96500573b49cb1e300b0be3cf71ccf3f505094` の CPAL 6 case を取得した。artifact ID は `15743367902`、digest は `sha256:b2993df50f8e49374ae5df27e4c04270bbf0ca9e37b8f5e96f5bb437abbe3b1e`。同 run の Native cell は未取得。旧 5 run の再集計と最新 baseline の評価は [closeout reassessment](closeout-reassessment.md) にある。

旧 run の event 照合と再集計コードは [旧 run の照合表](adapter-chunk-attribution/old-run-correlation.md) と [再集計スクリプト](analyze_adapter_chunk_attribution.py) を参照。

### Branch EXT-L3 比較結果

[Run 47203600510](https://github.com/scarecrow173/ruviform/actions/runs/47203600510) attempt 1 は Windows Server 2025 Datacenter x64（build 26100）で完了し、`gh run watch 47203600510 --exit-status` は exit 0。実測した head SHA は `be0118f2ca680319c9c5b2a77d3a74f254dbff74`。以降の probe 差分は既存 summary 項目の復元と run metadata の説明に限る。upstream は `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69`、WIL は `3c00e7f1d8cf9930bbb8e5be3ef0df65c84e8928` を使用した。

[Artifact 15772764001](https://github.com/scarecrow173/ruviform/actions/runs/47203600510/artifacts/15772764001) の ZIP は `sha256:862ca462533141ef8176891847b03cb48e69abfd32e4b823293698081db3b41f` と照合した。取得した raw artifact をローカルで再集約し、元の JSON と構造一致、Markdown とバイト一致を確認した。各 leg の endpoint、観測件数、分析値、raw JSONL・summary・metadata の digest は [保存した比較 JSON](upstream-sysvad-comparison/run47203600510-audio-comparison.json) を参照。RVF unprovision は exit 0、upstream cleanup の problems は空だった。

| Case | RVF CPAL | RVF Native | Upstream CPAL | Upstream Native |
| --- | ---: | ---: | ---: | ---: |
| R01 | 120/120 | 123/123 | 120/120 | 124/124 |
| R03 | 115/118 | 124/124 | 118/118 | 123/123 |
| R08 | 114/120 | 124/124 | 120/120 | 124/124 |

数値は stream position/QPC の取得件数 / render callback または write event の件数。RVF CPAL の R03 と R08 でそれぞれ 3 件と 6 件の `no-available-frames` があり、当該 callback は clock/write timestamp の取得対象外だった。host QPC と padding はその callback にも残った。

**B-01 の bounded acquisition は Pass（12/12、欠測 leg なし）。** すべての case で IAudioClock2 は available で、device position/QPC を取得した。全 case が各 probe の判定で `Burst` となり、raw QPC・stream/device position の逆行は 0 件。burst 条件付き・非 burst の raw QPC 逆行も 0 件だった。CPAL 生成と adapter の callback/playback timestamp も観測範囲で逆行 0 件だった。R01 と R08 は無注入でも burst が観測されたため、`Burst` だけで delay が trigger を作ったとは帰属できない。

同一 regression event への層横断の原因帰属は `NotRun`。再現条件が確立した場合は、同一 event を driver/ETW と raw probe で採取する。B-02 と B-03/B-04 はそれぞれ独立の evidence が必要であり、ここでは判定していない。

### ローカル検証

| Windows x64 で実行した検証 | 結果 |
| --- | --- |
| `mise run fmt-check` | exit 0 |
| `mise run check ruviform-audio-test` | exit 0 |
| `mise run lint ruviform-audio-test` | exit 0 |
| `mise run test ruviform-audio-test` | exit 0。手動 EXT-L3 は対象外 |
| `mise exec -- actionlint .github/workflows/upstream-sysvad-comparison.yml`、`mise exec -- prek run`、変更 PowerShell の parser | exit 0 |
| upstream primitive の `-SelfTest` | exit 0、endpoint 契約の合成 9 case |
| Native controller に不存在の MMDevice ID を指定 | controller exit 1、Cargo exit 0、3 case の summary と JSONL、run metadata 1 件を収集し、metadata は `not-run` |
| 比較器に過去 CPAL artifact の一時コピーと合成 Native artifact を入力 | 完全 12 行は exit 0。Native 全欠測および 1 case の不正 JSONL は exit 1。過去の CPAL metadata の repo は試験入力内で補った |

### 比較から残る制約

raw stream position/QPC と host QPC は異なる stream の相対値として比較する。padding、供給 frames、API status は対応する呼び出し単位で見る。CPAL の callback/playback timestamp と adapter 値は CPAL 系列に固有である。IAudioClock2 の欠測は device position を含む説明モデルの評価範囲を狭める。driver/ETW と独立した補正前 playback timestamp は未取得であり、同一 regression event の原因帰属は `NotRun`。決定的な誘発条件と production 修正の検証は別途必要である。

## CPAL レーン開発時の記録

本書は upstream SysVAD bounded comparison slice の実装・診断・ローカル検証証跡である。provisioned EXT-L3 comparison の Pass 証拠ではない。manual workflow 実走は merge 後に Coordinator が行い、その run artifact が正式な EXT-L3 evidence になる。

以下は run 47139955001 より前の記録である。run 47067351248 は upstream driver build が成立せず、run 47101627957 は `wdk` / `driver-build` / `package-stage` まで進んだが `cert-sign` で停止し、run 47113914467/47131038717 は install まで進んだが endpoint contract 側の誤りで readiness が成立しなかった。この時点では両 leg の provisioned artifact は欠測していた。

## run 47067351248 の失敗原因

run 47067351248（head SHA `f9985c4c28e57a499ebee5151b73ed1705ba24fc`）の `upstream-sysvad-state.json` は status `error`、detail `UPSTREAM_DRIVER_BUILD_FAILED`、driver-build stage exit 1 だった。保存した state は `run47067351248-upstream-sysvad-state.json`、build log は `run47067351248-stage-driver-build.txt` である。

build log では upstream source の compile と `TabletAudioSample.sys` の link/sign までは進み、失敗は次の 2 系統だった。

1. `INF verification exception: Unable to load DLL 'x86\InfVerif.dll'`
2. `x86\ApiValidator.exe` から呼ばれた `aitstatic` が exit 193（`ERROR_BAD_EXE_FORMAT`）

同じ run の RVF control leg は同じ runner で WDK install 後に driver build exit 0 だった。その log（`run47067351248-rvf-stage-wdk.txt`、`run47067351248-rvf-stage-driver-build.txt`）では、RVF 側が `MSBuild\Current\Bin\amd64\MSBuild.exe` を選んでいる。一方、failure 時点の upstream primitive は `vswhere -find 'MSBuild\**\Bin\MSBuild.exe'` の最初の候補をそのまま使う実装で、Visual Studio layout ではそれが 32-bit host の `Bin\MSBuild.exe` だった。

WDK 10.0.26100.6584 の layout を公式 NuGet package で確認した結果、`InfVerif.dll` と `ApiValidator.exe` は x64/arm64 用だけにあり、x86 用にはない。`WindowsDriver.Shared.Props` は `PROCESSOR_ARCHITECTURE` から `ApiValidator_Arch` / `ApiExtractor_Arch` を選ぶ。32-bit MSBuild host では x86 側が選ばれ、存在しない `x86\InfVerif.dll` と x64 binary を検査できない x86 側 validation path に入る。Microsoft の WDK known issues も x86 architecture の ApiValidator は x64 binary を検査できないと記録している。layout evidence は `wdk-10.0.26100.6584-toolchain-layout.txt` に記録した。

したがって原因は upstream source の不整合や WDK 未install ではなく、lane が x64 driver build に必要な 64-bit MSBuild host を選ばなかったことである。WDK install と Visual Studio toolset 自体は RVF leg が同一 runner で利用できていた。failure 時点の upstream state には選択した MSBuild path がなく、この診断を artifact だけから完結できない evidence gap もあった。

## run 47101627957 の signing failure

run 47101627957（head SHA `8cf9fee0db62a8282a72bfb60e794d19db5dea34`）では、amd64 MSBuild 選択により `wdk` / `driver-build` / `package-stage` が `ok` まで進んだ。保存した state は `run47101627957-upstream-sysvad-state.json`、stage 要約は `run47101627957-upstream-comparison-windows-2025.json`、package-stage log は `run47101627957-stage-package-stage.txt` である。

一方、`cert-sign` stage は `SIGN_OR_VERIFY_FAILED exit_sum=6` で停止した。保存した `run47101627957-stage-cert-sign.txt` では、sign/verify の各対象が `C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\arm64\signtool.exe` を起動し、`The specified executable is not a valid application for this OS platform` で process start に失敗している。exit_sum=6 は 3 対象 × sign/verify の 6 回がそれぞれ process start error の exit 1 になった合計である。

runner は AMD64 であり、arm64 PE binary は起動できない。修正前の `Find-UscTool` は PATH と WDK `bin` layout から見つけた最初の path を architecture なしに返していた。同じ WDK layout で抽出実行すると最初の候補は arm64 path だった。したがって原因は certificate や package ではなく、tool resolution が x64 host で起動できる architecture を選ばなかったことである。comparison merge は upstream leg の probe artifact がないため `not_run` であり、この workflow success も comparison Pass を意味しない。

## run 47113914467 の endpoint readiness failure

run 47113914467（merge SHA `1b6a03da5c00495383caeed1e4f3b7739d9efeb4`）では signtool x64 選択の修正が provisioned runner で確認され、upstream leg は environment から install/cleanup まで `ok` で完走した。RVF control leg も provision/probe/unprovision すべて exit 0 で、RVF-only comparison rows は raw/adapter/position regression 0 だった。残った blocker は `endpoint-readiness` stage の `UPSTREAM_RENDER_ENDPOINT_ABSENT` だけで、comparison は upstream leg 不在で `NotRun` のままだった。

state JSON の endpoint 列挙では active render endpoint として `SinkDescription Sample` / `SPDIF Interface` / `Headphones` / `Speakers`（いずれも suffix ` (Virtual Audio Device (WDM) - Tablet Sample)`）が十分な polling 後に見つかったが、期待名 `SYSVAD Wave Speaker` の exact match は 0 件だった。

pinned upstream source（`d49bb7d72f3651952b2b6e4ad28d14fe2247eb69`）と package artifact の generated INF（UTF-16）を照合し、次を確認した。

- `SYSVAD Wave Speaker` は `SYSVAD.WaveSpeaker.szPname`、つまり `AddInterface=%KSCATEGORY_RENDER%, %KSNAME_WaveSpeaker%, SYSVAD.I.WaveSpeaker` に対応する wave interface の friendly name であり、MMDevice endpoint 名ではない。
- MMDevice endpoint 名は OS audio endpoint builder が jack topology から `<jack 表示名> (<DeviceDesc>)` として生成する。speaker bridge pin の jack description は `EndpointsCommon/speakertoptable.h` で `KSNODETYPE_SPEAKER` / `KSAUDIO_SPEAKER_STEREO` / `ePortConnIntegratedDevice` であり、`speakertopo.cpp` は `KSPROPERTY_JACK_DESCRIPTION` をサポートするため `PKEY_AudioEndpoint_JackSubType` に反映される。英語 OS では endpoint 名は `Speakers (Virtual Audio Device (WDM) - Tablet Sample)` となり、run artifact の観測と一致する。
- INF `AddInterface` refstring は `WaveSpeaker` / `TopologySpeaker` で、endpoint の device interface reference path 末尾に現れる。

したがって原因は driver install/provisioning ではなく、lane が INF interface friendly name を MMDevice endpoint 名と誤認していたことである。

## run 47131038717 の endpoint contract recheck

run 47131038717（merge SHA `29ee7958`、PR #1160 取込後）では endpoint selection contract が生成 INF/pinned source を読み、`endpoint-contract` stage は `ok` まで進んだ。しかし `endpoint-readiness` は `UPSTREAM_RENDER_ENDPOINT_ABSENT` で停止した。artifact では目的 `Speakers (Virtual Audio Device (WDM) - Tablet Sample)` が render flow、jack subtype `{DFF21CE1-F70F-11D0-B917-00A0C9223196}`、wave interface refstring 末尾 `wavespeaker`、parent `{1}.ROOT\MEDIA\0000`、DeviceDesc suffix を満たしていたが、MMDevice topology backlink だけ null だった。Headphones/SPDIF も topology backlink null で、HDMI だけ `topologyhdmi` backlink を持っていた。

pinned source では `ENDPOINT_MINIPAIR SpeakerMiniports` が `TopologySpeaker` と `WaveSpeaker` を同じ pair に置き、`SpeakerTopologyPhysicalConnections` が topology wave-out source と wave render source を `CONNECTIONTYPE_WAVE_OUTPUT` で接続する。generated INF は `WaveSpeaker`/`TopologySpeaker` の AddInterface/refstring を公開する。一方、MMDevice registry が endpoint ごとに topology backlink property を必ず公開するという contract は upstream INF/source に存在しない。

したがって `topology_interface_reference=null` は driver install/provisioning failure ではなく、それを必須化した selector の contract error である。詳細な artifact 照合は `upstream-sysvad-comparison/endpoint-contract-recheck-run47131038717.txt` に記録した。

## lane 修正

`tools/virtual-audio-driver/Invoke-UpstreamSysVadComparison.ps1` を次のように修正した。

- Visual Studio の MSBuild候補から `Bin\amd64\MSBuild.exe` を優先選択する。
- 選択結果を `msbuild_host_arch` として判定し、amd64 以外しかない場合は build せず `wdk` stage `absent` / detail `WDK_TOOLCHAIN_INCOMPLETE` で止める。
- x64 `InfVerif.dll`、`ApiValidator.exe`、`aitstatic.exe` の存在を toolchain surface に数え、不足時も同じ fail-closed stage で止める。
- 選択した MSBuild path、host arch、toolset/header/lib/validation tool count を state JSON の `toolchain` に残す。
- `wil` submodule commit が state に空で残っていた artifact contract 違反を修正した。
- `signtool.exe` candidate を PE machine type で分類し、x64 を優先、x64 不在時だけ x86 を x64 host compatible fallback として選択する。
- arm64/unknown candidate だけの場合は sign/verify を起動せず、`cert-sign` stage `absent` / detail `SIGNTOOL_HOST_COMPATIBLE_ABSENT` で停止する。candidate 無しは `SIGNTOOL_ABSENT` と区別する。
- `cert-sign` stage log に全 candidate の machine/path、成功時の stage detail に `signtool_machine` と選択 path を残す。
- endpoint selection を upstream endpoint contract ベースに置き換えた。`endpoint-contract` stage で生成 INF と pinned source から interface/refstring/minipair pairing/jack 情報を静的確認し、欠測時は `UPSTREAM_ENDPOINT_CONTRACT_UNPROVEN` で停止する。
- 選択は render flow、`PKEY_AudioEndpoint_JackSubType` = `KSNODETYPE_SPEAKER`、wave interface reference の `WaveSpeaker` refstring 末尾一致、parent device reference の install devnode instance id 一致、INF `DeviceDesc` suffix の合成で一意化する。`TopologySpeaker` pairing は pinned source の `ENDPOINT_MINIPAIR SpeakerMiniports` から静的検証し、MMDevice topology backlink は informational evidence として残すが selection 条件にしない。OS 生成の localize 可能な名前 prefix と INF wave interface friendly name は選択条件に使わない。
- 候補 0 は `UPSTREAM_RENDER_ENDPOINT_ABSENT`、複数は `UPSTREAM_RENDER_ENDPOINT_AMBIGUOUS` で fail-closed とし、全 render 候補の per-check 失敗内訳を state JSON `endpoint.candidates` に残す。解決した実 endpoint の friendly name を `RF1118_OUTPUT_ENDPOINT_NAME` として probe へ渡す。
- 旧実装の `SYSVAD*` prefix filter と exact name 期待を除去した。broad な部分一致や先着選択への fallback はない。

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

### signtool host selection

PowerShell AST で signing tool resolution 関数だけを抽出し、local WDK 10.0.26100 layout に対して実行した。修正前の `Find-UscTool` は arm64 path を返し、修正後は x64 path と `selected_machine=x64` を返した。synthetic candidate ordering では、arm64 が先でも x64 を優先すること、x64 不在時だけ x86 fallback を選ぶこと、arm64/unknown のみでは null になることを確認した。結果は `signtool-host-selection-smoke.txt` に記録した。この smoke は tool selection の確認であり、driver package の実署名証拠ではない。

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
| signtool host selection smoke | exit 0 / selected x64 |
| local environment guard smoke | exit 1 expected / `UNSUPPORTED_ENVIRONMENT` |
| `mise run check ruviform-audio-test` | exit 0 |
| `mise run lint ruviform-audio-test` | exit 0 |
| `mise run test ruviform-audio-test` | exit 0 |
| run artifact JSON parse | exit 0 |
| endpoint selection selftest（`-SelfTest`、9 synthetic case） | exit 0 / `endpoint-selection-selftest.txt` |
| live endpoint registry property extraction + fail-closed selection smoke | exit 0 / `endpoint-registry-live-evidence.txt` |
| upstream INF/source contract needle 照合（`Test-UscEndpointContractSource` を run 47131038717 generated INF artifact + pinned clone へ実行） | exit 0 / 全 13 needle `found=True` / `endpoint-contract-source-validation.txt` |

補助証拠として、Windows PowerShell 5.1 parser では既存の `Compare-RvfUpstreamCpalArtifacts.ps1` が PowerShell 7 構文差分により parse error となる。workflow の実行 shell は `pwsh` であり、canonical な parser 検査も `pwsh` で行った。

## merge後 provisioned run で確認すべき artifact/stage

merge後の manual workflow run では、少なくとも次を確認する必要がある。

1. upstream `wdk` stage が `ok` で、state JSON `toolchain.msbuild` が `Bin\amd64\MSBuild.exe`、`msbuild_host_arch` が `amd64`。
2. `driver-build` stage が `ok` で、`ComponentizedAudioSample.inf`、`tabletaudiosample.sys`、`keywordDetectorContosoAdapter.dll`、`sysvad.cat` の hash が state JSON に残る。
3. `cert-sign` stage が `ok` なら、detail に `signtool_machine=x64` または x64 不在時の host-compatible fallback を示す `signtool_machine=x86` と選択 path が残る。detail の path が arm64 であってはならない。
4. x64/x86 `signtool.exe` がない環境では、`cert-sign` stage `absent` / detail `SIGNTOOL_HOST_COMPATIBLE_ABSENT` または `SIGNTOOL_ABSENT` で停止する。sign/verify 未実行を成功扱いにしない。
5. build/install/endpoint/probe が成立しない場合、state JSON の正確な stage（`wdk`、`driver-build`、`cert-sign`、`driver-install`、`endpoint-readiness`、`cpal-probe`）が `blocked` / `absent` / `error` として残る。
6. 両 leg の 3 case artifact がそろった場合だけ `rvf-upstream-comparison.json` が acquisition `Pass` になる。workflow success や state 存在だけを comparison Pass に読み替えない。
7. `endpoint-contract` stage が `ok` で、contract evidence の 13 needle がすべて `found=true`。
8. `endpoint-readiness` stage が `ok` の場合、detail の endpoint が `Speakers (Virtual Audio Device (WDM) - Tablet Sample)` で、state JSON `endpoint.matched_id`・`endpoint.candidates` の jack/`WaveSpeaker` wave interface refstring/parent 証拠が残る。MMDevice topology backlink は null でも失敗ではなく、値があれば informational evidence として残る。cpal-probe summary の endpoint が同じ名前であること。
9. `endpoint-readiness` が `absent` / `ambiguous` の場合、全候補の per-check 失敗内訳（`endpoint.candidates[].failed_checks`）が artifact に残り、どの contract 要素が provisioned runner で成立しなかったかをそこから判断する。失敗を Pass に読み替えない。

## 未実施 / NotRun / gap

- signing repair 後の upstream SysVAD source build/sign/install/probe on GitHub-hosted runner: `NotRun`。merge後 manual workflow で実施。
- upstream SysVAD install/endpoint readiness/cleanup: `NotRun`。同上。
- RVF/upstream bounded 3 case 実測と comparison table: `NotRun`。upstream leg の complete artifact 未取得。
- Native WASAPI leg: `NotRun`。本 slice では acceptance に必須か、CPAL-only narrowing を受け入れるかを判断しない。Issue の RVF/Upstream × CPAL/Native 比較条件には gap が残る。
- xrun/device-loss fault 観測: `NotRun`。本 slice の非目標。

## close 判定への影響

本 slice は upstream comparison lane の build toolchain contract と signing tool architecture selection を修正したが、signing repair 後の provisioned run 未実施のため closeout evaluation の upstream comparison verdict を `Pass` に変えない。merge後 run が完走すれば `rvf-upstream-comparison.json` に RVF/upstream 比較表と raw/adapter regression 判定が入る。build、signing、または provisioning が成立しない場合は state JSON の stage 単位 blocked/absent/error/unsupported 情報が残る。
