---
id: "DESIGN-Rf1118UpstreamSysvadComparison01"
type: "design"
status: "proposed"
title: "rf#1118 upstream SysVAD bounded comparison 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-upstream-sysvad-comparison.md"
  references:
    - "docs/designs/rf1118-adapter-chunk-attribution.md"
    - "evidence/rf1118/cpal-wasapi-raw-probe.md"
metadata:
  issue: 1118
---

# rf#1118 upstream SysVAD bounded comparison 設計

## 設計判断

### 既存 probe 拡張と専用 workflow の選択

既存 `virtual-audio-driver-probe.yml` に stage を追加せず、専用 workflow `.github/workflows/upstream-sysvad-comparison.yml` に分離した。理由は次のとおりである。

1. upstream SysVAD は RVF driver と同じ driver store / root-enumerated MEDIA devnode / audio endpoint 名前空間へ影響する。既存 lane の後続 stage へ混入すると、cleanup 失敗時に RVF 側 evidence の解釈を汚染する。
2. 比較は RVF control leg と upstream leg を同一 runner で sequential に行う必要がある。既存 lane は RVF 側の広い endpoint/MIDI/fault survey を持ち、upstream の full source build を追加すると timeout と artifact 解釈が悪化する。
3. 専用 lane にすると required CI と独立な manual evidence という位置づけを変えずに、artifact を小さく保てる。

### RVF control leg

RVF 側は既存 `Provision-RvfVirtualAudioEndpoint.ps1` / `Unprovision-RvfVirtualAudioEndpoint.ps1` を変更せずに使う。新しい `Invoke-RvfCpalControlLeg.ps1` は次だけを行う薄い orchestrator である。

1. 既存 RVF provisioning primitive を Release/x64 で実行する。
2. CPAL probe を `RF1118_CPAL_CASES=r01-control,r03-post8_47ms,r08-cpal-raw` で実行する。
3. artifact を `rvf-cpal-wasapi-probe/` へ収集する。
4. 成功・失敗にかかわらず unprovision primitive を実行する。

endpoint selection は RVF 側では従来どおり virtual-name hints を使う。RVF provisioning 契約や production driver は変更しない。

### upstream SysVAD leg

`Invoke-UpstreamSysVadComparison.ps1` は upstream 側の build/provisioning/probe/cleanup を所有する。主な段階は次のとおりである。

1. environment: GitHub-hosted Windows Server 2025 x64 admin ephemeral runner 以外では blocked。local/self-hosted mutation を拒否する。
2. source-acquire: ruviform SHA を検査し、upstream pinned commit を sparse checkoutする。`wil` submodule は upstream が記録する commit で初期化する。
3. wdk: WindowsKernelModeDriver10.0 toolset・kernel headers/libs に加え、x64 driver validation tool（`InfVerif.dll`、`ApiValidator.exe`、`aitstatic.exe`）と 64-bit MSBuild host を確認し、不在なら job-local に WDK を install する。WDK 10.0.26100 の validation tool は host process architecture で選ばれるため、Visual Studio layout では `MSBuild\Current\Bin\amd64\MSBuild.exe` を優先する。amd64 host または x64 validation tool がない場合は build へ進まず、`wdk` stage `absent` / `WDK_TOOLCHAIN_INCOMPLETE` として残す。
4. driver-build: upstream `sysvad.sln` を amd64 MSBuild host で build し、生成 INF/sys/dll/cat を確認する。
5. cert/sign: ephemeral self-signed certificate を作り、Root/TrustedPublisher に入れて sys/dll/cat を署名・検証する。`signtool.exe` は PATH と WDK `bin` layout から候補を集め、PE machine type で x64/x86/arm64/unknown を分類する。x64 host では x64 を優先し、x64 不在時だけ x86 を選ぶ。arm64/unknown だけなら sign/verify を起動せず `cert-sign` stage `absent` の fail-closed evidence とし、candidate 無しの `SIGNTOOL_ABSENT` と host-compatible 無しの `SIGNTOOL_HOST_COMPATIBLE_ABSENT` を区別する。
6. install: `pnputil /add-driver /install` で driver store へ入れ、`TestDevice.ps1` で `ROOT\sysvad_ComponentizedAudioSample` の MEDIA devnode を作る。
7. endpoint readiness: upstream endpoint contract に基づき、install した devnode instance に属する speaker render endpoint を一意に解決する。runtime selection は broad な名前推測や先着 endpoint 選択をせず、次をすべて満たすものだけを選ぶ。(a) MMDevice render flow、(b) `PKEY_AudioEndpoint_JackSubType` = `KSNODETYPE_SPEAKER`、(c) endpoint の wave filter interface reference が INF `AddInterface` refstring `WaveSpeaker` で終わる、(d) parent device reference が install devnode instance id と一致する、(e) friendly name が INF `DeviceDesc` suffix ` (Virtual Audio Device (WDM) - Tablet Sample)` を持つ。`TopologySpeaker` は `ENDPOINT_MINIPAIR SpeakerMiniports` が `WaveSpeaker` と同じ pair に置く static contract であり、`endpoint-contract` stage で generated INF と pinned source から検証する。MMDevice registry の topology backlink は endpoint ごとに存在するとは限らず、run 47131038717 でも目的 speaker endpoint で null だったため selection 条件にしない。INF wave interface friendly name `SYSVAD Wave Speaker` は MMDevice endpoint 名ではない。OS が生成する endpoint 名の prefix（英語 OS では `Speakers`）は localize されるため contract に含めず、解決した実 endpoint の friendly name を次段へ渡す。候補 0 なら `absent`、複数なら `ambiguous` で fail-closed とし、全候補の per-check 失敗内訳を state JSON に残す。contract 検証に先立ち、生成 INF と pinned source から interface/refstring/minipair pairing/jack 情報が存在することを `endpoint-contract` stage で静的に確認し、欠ければ `UPSTREAM_ENDPOINT_CONTRACT_UNPROVEN` で停止する。
8. cpal-probe: 既存 CPAL probe を同じ 3 case/filter で実行する。endpoint readiness で解決した実 endpoint の friendly name を `RF1118_OUTPUT_ENDPOINT_NAME` exact name として渡し、`RF1118_COMPARISON_DRIVER_KIND=upstream-sysvad` を渡す。
9. cleanup: devnode、published INF、証明書を best-effort で除去し、audio service を再起動する。

upstream INF は base componentized sample のみを使う。APO extension INF は install しない。したがって今回の upstream leg は upstream SysVAD base render endpoint の観測であり、APO 込み製品構成の観測ではない。

### CPAL probe の最小拡張

`crates/ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs` には production 非依存の診断入力だけを追加した。

- `RF1118_CPAL_CASES`: comma 区切りの事前宣言 label subset。未知 label は fail-closed。
- `RF1118_OUTPUT_ENDPOINT_NAME`: case-insensitive exact endpoint name。
- `RF1118_OUTPUT_ENDPOINT_HINTS`: exact name がない場合の substring hint list。
- `RF1118_COMPARISON_DRIVER_KIND`: summary/run metadata に comparison leg を記録する。

環境変数がない既存呼び出しでは従来どおり 14 case / virtual-name hints を使う。これにより既存 `virtual-audio-driver-probe.yml` の挙動を変えない。新たな production API、timestamp semantics、CPAL/vendor 実装は変更していない。

### artifact comparison

`Compare-RvfUpstreamCpalArtifacts.ps1` は両 leg の summary/events を読み、`rf1118-rvf-upstream-cpal-comparison/v1` JSON と Markdown 比較表を生成する。比較器は regression を隠さず、件数差と presence 差をそのまま出す。一方が欠測なら comparison status は `NotRun` であり、片側だけから driver/adapter 判定を行わない。

## Native WASAPI 比較

各 driver の既存 provision から cleanup までの間に、CPAL と Native の stream を順番に開く。Native は upstream primitive の検証済み render endpoint ID、または RVF provision state の一意な Ruviform render endpoint ID を完全一致で選択する。集約時に CPAL の観測 endpoint ID も同じ ID と照合する。

Native の有効な書き込みごとに raw stream position/QPC、ホスト QPC、padding、供給 frames、API status を採取する。IAudioClock2 の可用性と device position/QPC の取得件数を case ごとに残す。CPAL 側の生成 timestamp と adapter 側の値は CPAL leg に記録する。Native の period-sized chunk と CPAL の一括 drain では trigger 判定の基礎が異なるため、各系列の観測母数と併せて解釈する。独立した補正前 playback 値と driver/ETW を使った同一 event の相関はこの比較では取得できない。

## cleanup 安全性

OS mutation は次に限定する。

- job-local WDK install（GitHub-hosted ephemeral runner のみ）。
- ephemeral certificate の LocalMachine My/Root/TrustedPublisher 登録。
- upstream package の driver store staging。
- `ROOT\sysvad_ComponentizedAudioSample` devnode。
- RVF primitive が従来行う provisioning/mic consent（既存 primitive の cleanup に委譲）。

upstream script は endpoint/probe が失敗しても `finally` で cleanup する。certificate thumbprint、published INF name、instance id を state JSON に記録し、自分が作ったものだけを削除する。bcdedit testsigning flag と reboot は変更しない。

## 既知の限界

- `R08-idle-recovery` は厳密な idle-recovery trigger ではなく、既存 `r08-cpal-raw` への conservative mapping である。
- upstream SysVAD endpoint topology は RVF cable-style loopback と同じではない。render-only に限定し、capture pair や round-trip は比較しない。
- upstream build は WindowsApplicationForDrivers/WindowsKernelModeDriver toolset を含む複数 project に依存する。toolchain 差異で build できない場合は driver-build stage の error/blocked として記録し、手動修正や prebuilt binary で回避しない。
- endpoint 名の prefix（`Speakers` 等）は OS audio endpoint builder が jack topology から生成する localize 可能な表示名であり、upstream INF/source の contract ではない。このため selection は名前完全一致に依存せず、jack subtype・wave interface refstring・parent devnode instance・INF DeviceDesc suffix の組み合わせで一意化する。MMDevice property store の wave interface reference と parent device reference は undocumented な registry-backed property であり、runner image の MMDevices layout に依存する。topology backlink property も informational evidence として記録するが、upstream INF/source はその存在を endpoint contract として保証しない。run 47131038717 artifact では目的 speaker endpoint で topology backlink が null、wave/jack/parent/device identity は正しかった。これら runtime property が欠けた場合は endpoint-readiness が per-check 失敗内訳つきで fail-closed となり、別 endpoint への fallback は行わない。
