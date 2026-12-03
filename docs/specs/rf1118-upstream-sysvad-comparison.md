---
id: "SPEC-Rf1118UpstreamSysvadComparison01"
type: "spec"
status: "proposed"
title: "rf#1118 upstream SysVAD bounded comparison"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-upstream-sysvad-comparison.md"
  references:
    - "docs/specs/rf1118-cpal-raw-probe.md"
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
    - "evidence/rf1118/closeout-evaluation.md"
metadata:
  issue: 1118
---

# rf#1118 upstream SysVAD bounded comparison

## 目的とスコープ

本書は Issue `scarecrow173/ruviform#1118` の upstream SysVAD bounded comparison slice の契約を定める。未改変 upstream SysVAD を source build し、RVF virtual audio driver と upstream SysVAD それぞれで CPAL と Native WASAPI の render-only 観測を 3 case 取得する。観測した clock と buffer の系列を、driver 層と adapter 層の切り分け材料として残す。

本 slice は診断 slice であり、production 修正ではない。production timestamp 契約、RVF driver production 実装、CPAL/vendor 実装、consumer repository、docs index、Issue close は変更しない。upstream driver を repo へ恒久組み込みせず、prebuilt `.sys` / `.cat` / `.cer` も commit しない。

## 比較条件

比較対象は render-only の CPAL と Native WASAPI output path とする。capture、MIDI、xrun/device-loss fault injection は別の検証で扱う。

事前宣言する case は次の 3 本で、各 1.2 s bounded observation とする。

| Case | CPAL | Native WASAPI | 条件 |
| --- | --- | --- | --- |
| R01 | `r01-control` | `r01-control` | delay injection なし |
| R03 | `r03-post8_47ms` | `r03-post8_47ms` | 初期 delay 25 ms、post-burst delay 8.47 ms |
| R08 | `r08-cpal-raw` | `r08-native` | 各 API の raw baseline |

`R08-idle-recovery` という label は既存 CPAL case matrix に存在しない。本 slice は観測を無制限に増やさないため、新しい trigger family を追加せず、既存 bounded R08 raw case `r08-cpal-raw` への conservative mapping として記録する。この mapping は idle-recovery trigger の厳密再現ではなく、同じ R08 系 raw baseline の bounded 観測である。

固定条件は既存 CPAL probe と同じ 48 kHz / stereo / f32 / requested 480 frames / 1200 ms observation / single threaded case execution とする。endpoint topology、WASAPI share mode、period、notification 実装の完全一致は upstream driver 側の sample topology に依存するため、完全一致を主張しない。不一致は比較 artifact の limitation として残す。

## upstream build toolchain 契約

upstream SysVAD の x64 source build では、WDK validation tool を正しい architecture で実行できることを契約に含める。具体的には、64-bit MSBuild host（Visual Studio layout の `MSBuild\Current\Bin\amd64\MSBuild.exe`）と、x64 用 `InfVerif.dll` / `ApiValidator.exe` / `aitstatic.exe` を必要とする。これらがない環境で build を試行せず、primitive は `wdk` stage `absent` / `WDK_TOOLCHAIN_INCOMPLETE` で停止する。32-bit MSBuild host の選択や x86 validation tool 欠損を InfVerif/ApiValidator の無効化で隠してはならない。

ephemeral signing に使う `signtool.exe` は、Windows Server 2025 x64 host で起動できる architecture でなければならない。primitive は候補ファイルの PE machine type を読み、x64 を優先し、x64 がない場合だけ x86 を host-compatible fallback として選ぶ。arm64 や不明な machine type だけしかない場合は sign を試行せず、`cert-sign` stage `absent` / detail `SIGNTOOL_HOST_COMPATIBLE_ABSENT` で停止する。候補自体がない場合は `SIGNTOOL_ABSENT` と区別する。署名検査の省略や外部 prebuilt signed binary の利用で代替してはならない。

## upstream endpoint selection 契約

upstream SysVAD は複数の render endpoint（speaker/headphone/SPDIF/sink）を公開する。本 slice が観測するのは stereo speaker render endpoint 1 つであり、選択は upstream INF/source が作る endpoint contract に基づかなければならない。

contract は runtime selection evidence と upstream source の static pairing evidence に分ける。runtime selection は次をすべて満たす endpoint だけを選ぶ。(a) MMDevice render flow、(b) `PKEY_AudioEndpoint_JackSubType` = `KSNODETYPE_SPEAKER`（upstream `speakertoptable.h` の bridge pin jack description 由来）、(c) endpoint の wave filter interface reference が INF `AddInterface` refstring `WaveSpeaker` で終わる、(d) endpoint の parent device reference が当該 lane が install した devnode instance id と一致する、(e) friendly name が INF `DeviceDesc` suffix ` (Virtual Audio Device (WDM) - Tablet Sample)` で終わる。`TopologySpeaker` は upstream `ENDPOINT_MINIPAIR SpeakerMiniports` で `WaveSpeaker` と同じ pair に static に結び付けられ、物理接続も `CONNECTIONTYPE_WAVE_OUTPUT` として定義されるため、`endpoint-contract` stage で source/INF から証明する。一方、MMDevice endpoint registry の topology backlink property は upstream INF/source が保証する endpoint contract ではなく、run 47131038717 でも speaker endpoint で null だったため selection 条件にしない。INF wave interface friendly name `SYSVAD Wave Speaker` は MMDevice endpoint 名ではなく、選択条件に使ってはならない。OS が jack topology から生成する endpoint 名の prefix（英語 OS では `Speakers`）は localize 可能であり、これも選択条件にしない。

候補がちょうど 1 つの場合だけ probe を実行し、解決した実 endpoint の friendly name を exact name として渡す。候補 0 は endpoint-readiness `absent`、複数は `ambiguous` で fail-closed とし、broad な部分一致や先着 endpoint への fallback を行わない。いずれの場合も全 render 候補の per-check 失敗内訳を state JSON に残す。

## 比較項目

CPAL の RVF と upstream SysVAD で、case ごとに次を記録する。

1. write-window 発生率: CPAL write window 数 / output callback 数、complete adapter match、frame/cursor mismatch、unconsumed callback。
2. raw regression: CPAL callback timestamp、playback timestamp、raw QPC、stream position、device position regression。
3. adapter regression: adapter callback timestamp、playback timestamp regression。
4. position/padding/call ordering: stream/device position regression、padding 観測数・min/max、process ordinal の順序違反。
5. endpoint selection、stream format/buffer size、artifact digest、run provenance。

Native と共通の項目は raw stream position/QPC、host QPC、padding、供給 frames、API status である。IAudioClock2 の可用性と取得結果は leg ごとに記録する。CPAL 生成の callback/playback timestamp と adapter 値は CPAL leg 固有である。driver/ETW と独立した補正前 playback timestamp の欠測は、原因層を確定する際の限界として記録する。

## 判定語彙と意味境界

`audio-comparison.json` の `Pass` は、4 leg × 3 case の clock/buffer 観測を取得し、endpoint と同一 run の repo/SHA を照合できたことを示す。欠測や来歴不一致は理由を添えて `NotRun` とする。`Burst` / `NoTrigger` / `Unsupported` は case の trigger 観測を表す。原因帰属には同一現象について層をまたいだ証拠が必要である。

upstream で再現しないことは RVF driver defect の証明ではない。endpoint topology と timing が異なり得るためである。upstream で再現することは RVF driver 固有でない adapter 側 timestamp 合成の追加確認にはなるが、それだけで production 修正内容を確定しない。

## upstream source build 契約

upstream baseline は `microsoft/Windows-driver-samples` commit `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` とする。workflow は job 内一時領域へ sparse checkout し、`audio/sysvad` と submodule `wil` だけを取得する。MS-PL license ファイル hash、upstream commit、submodule commit、ruviform checkout SHA を state JSON に記録する。

build は upstream `audio/sysvad/sysvad.sln` を Visual Studio/WDK toolset で行う。生成された `ComponentizedAudioSample.inf`、`tabletaudiosample.sys`、`keywordDetectorContosoAdapter.dll`、`sysvad.cat` を package とみなし、job-local な ephemeral code signing certificate で test-sign する。証明書・driver store entry・root-enumerated devnodeは job 内 cleanup で除去する。外部 prebuilt binary の download または commit は禁止する。

## workflow 契約

`.github/workflows/upstream-sysvad-comparison.yml` は `workflow_dispatch` 専用の独立 manual lane とする。required CI gate、ci-summary needs、ruleset には接続しない。Windows Server 2025 GitHub-hosted x64 runner 1 leg で、RVF control leg → RVF cleanup → upstream SysVAD leg → upstream cleanup → artifact comparison を sequential に実行する。sequential にする理由は、driver store・endpoint 名前空間・audio service state を同一 runner で制御し、cleanup 安全性と条件記録を優先するためである。

各 leg の失敗・endpoint 不在は evidence であり job failure ではない。job failure は primitive contract violation、checkout failure、artifact upload failure に限る。cleanup と artifact upload は `if: always()` とする。testsigning flag や reboot は変更しない。

## artifact 契約

artifact は少なくとも次を含む。

- `upstream-sysvad-state.json` — schema `upstream-sysvad-comparison/v1`、source/build/sign/install/endpoint/probe/cleanup stage、upstream/license/package hash。
- `rvf-control-leg-state.json` — schema `rf1118-rvf-cpal-control-leg/v1`、RVF provision/probe/unprovision 結果。
- `cpal-wasapi-events-*.jsonl` と `cpal-wasapi-summary-*.json` — RVF/upstream 両 leg、3 case ずつ。
- `native-wasapi-events-*.jsonl` と `native-wasapi-summary-*.json` に両 driver の 3 case を収録する。`audio-comparison.json` と `audio-comparison.md` に 12 case の取得判定、観測範囲、欠測理由を記録する。
- `rvf-upstream-comparison.json` — schema `rf1118-rvf-upstream-cpal-comparison/v1`。
- `rvf-upstream-comparison.md` — 人間向け比較表。
- artifact manifest と stage log。

digest は artifact 取得側で記録し、改ざんや欠測を正常値へ置き換えない。
