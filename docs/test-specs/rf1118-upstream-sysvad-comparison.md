---
id: "TESTSPEC-Rf1118UpstreamSysvadComparison01"
type: "test-spec"
status: "proposed"
title: "rf#1118 upstream SysVAD bounded comparison テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-upstream-sysvad-comparison.md"
  references:
    - "docs/designs/rf1118-upstream-sysvad-comparison.md"
metadata:
  issue: 1118
---

# rf#1118 upstream SysVAD bounded comparison テスト仕様

## 事前宣言

対象は `.github/workflows/upstream-sysvad-comparison.yml` の Windows Server 2025 x64 manual lane である。必須入力は ruviform checkout SHA、upstream pinned commit `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69`、Release/x64、4 leg × 3 case、各 1.2 s observation とする。

## テストケース

### TC-01: upstream source provenance

- upstream checkout HEAD が pinned commit と一致する。
- `audio/sysvad` と `wil` の sparse checkout である。
- `wil` submodule commit、LICENSE hash、ruviform checkout SHA が state JSON にある。
- prebuilt binary use flag が false であり、外部 binary download がない。

### TC-02: source build/package

- `sysvad.sln` build が成功するか、失敗 stage が `driver-build` error として残る。
- build 前に state JSON `toolchain.msbuild` が `Bin\amd64\MSBuild.exe`、`toolchain.msbuild_host_arch` が `amd64` であり、x64 `InfVerif.dll` / `ApiValidator.exe` / `aitstatic.exe` count が 1 以上である。
- 64-bit MSBuild host または x64 validation tool がない場合は `wdk` stage `absent` / `WDK_TOOLCHAIN_INCOMPLETE` で停止し、`driver-build` を成功扱いにしない。
- 成功時は `ComponentizedAudioSample.inf`、`tabletaudiosample.sys`、`keywordDetectorContosoAdapter.dll`、`sysvad.cat` が生成 package に存在する。
- INF/sys/cat/dll の SHA-256 が state JSON にある。
- 生成 INF の token 未解決、必要 file 欠測、catalog 欠測を成功とみなさない。

### TC-03: signing/install/cleanup

- ephemeral certificate thumbprint が state JSON にある。
- `signtool.exe` の選択で x64 host 実行不可能な arm64/unknown candidate を使わない。x64 candidate を優先し、x64 がない場合だけ x86 fallback を使う。
- x64/x86 candidate がない場合は `cert-sign` stage `absent` であり、candidate 無しなら detail `SIGNTOOL_ABSENT`、arm64/unknown のみなら `SIGNTOOL_HOST_COMPATIBLE_ABSENT` として停止する。sign/verify 未実行を成功扱いにしない。
- sys/dll/cat の sign/verify が成功する。成功時の `cert-sign` detail には `signtool_machine` と選択 path が残る。
- `pnputil` published INF name と root-enumerated instance id が state JSON にある。
- cleanup で自分が作った devnode、published INF、certificate を削除する。cleanup failure は隠さず stage error にする。

### TC-04: endpoint contract/readiness

- `endpoint-contract` stage が `ok` であり、生成 INF に `WaveSpeaker` / `TopologySpeaker` の `AddInterface` refstring と `SYSVAD.WaveSpeaker.szPname`、pinned source に `WaveSpeaker` / `TopologySpeaker` を同じ `ENDPOINT_MINIPAIR SpeakerMiniports` で pair 付ける構造・`CONNECTIONTYPE_WAVE_OUTPUT`・`KSNODETYPE_SPEAKER`・`KSAUDIO_SPEAKER_STEREO`・`ePortConnIntegratedDevice` が確認できる。欠測時は `UPSTREAM_ENDPOINT_CONTRACT_UNPROVEN` で停止し、install 済み endpoint 名の推測で代替しない。
- endpoint selection は active render endpoint のうち次をすべて満たすものを一意に選ぶ。(a) `PKEY_AudioEndpoint_JackSubType` = `KSNODETYPE_SPEAKER`、(b) wave filter interface reference が refstring `WaveSpeaker` で終わる、(c) parent device reference が install した devnode instance id と一致する、(d) friendly name が INF `DeviceDesc` suffix ` (Virtual Audio Device (WDM) - Tablet Sample)` で終わる。MMDevice registry topology backlink は informational evidence であり selection 条件にしない。OS 生成の localize 可能な prefix（`Speakers` 等）や wave interface friendly name `SYSVAD Wave Speaker` は選択条件にしない。
- 一意に解決できた場合だけ cpal-probe へ進み、解決した実 endpoint の friendly name を exact name として渡す。候補 0 なら `UPSTREAM_RENDER_ENDPOINT_ABSENT`、複数なら `UPSTREAM_RENDER_ENDPOINT_AMBIGUOUS` で absent/blocked とし、別 endpoint を無断選択しない。全 render 候補の per-check 失敗内訳が state JSON `endpoint.candidates` に残る。

### TC-05: bounded CPAL cases

RVF/upstream 両 leg で次の 3 本だけを実行する。

1. `r01-control`
2. `r03-post8_47ms`
3. `r08-cpal-raw`（R08-idle-recovery の conservative mapping）

各 case で summary/event artifact が存在し、case verdict が `Pass` の場合のみ observation acquisition として扱う。3 本以外の case を upstream comparison へ追加しない。

### TC-06: comparison artifact

`rvf-upstream-comparison.json` と `.md` に次が残る。

- write-window 発生率、complete adapter match、frame/cursor mismatch。
- raw callback/playback regression、raw QPC regression。
- adapter callback/playback regression。
- stream/device position regression。
- padding observed count/min/max、process ordinal ordering violation。
- endpoint name/selection、artifact SHA-256。

片側または 1 case でも artifact が欠測したら comparison status は `NotRun` とする。

## Native WASAPI の比較判定

`native-wasapi-probe` に各 driver の R01、R03、R08-native の summary、JSONL、run metadata があることを確認する。完全一致の endpoint ID、repo/SHA、固定条件、event 件数、overflow、比較対象の観測件数を検査する。`audio-comparison.json` の全 12 行が取得 `Pass` のときに 2×2 比較を成立とする。summary/JSONL の片方がない、選択 endpoint が異なる、必須観測が欠ける場合は行と全体を `NotRun` とする。IAudioClock2 の欠測と driver/ETW 未実施は原因帰属の制約に記録する。

## CPAL 既存集約の判定

- comparison `Pass`: RVF/upstream 両 leg、3 case ずつの bounded artifact がそろった。regression 不存在を意味しない。
- `NotRun`: workflow未実行、case artifact 欠測、片側 leg 欠測。
- `Unsupported`: GitHub-hosted ephemeral Windows Server 2025 x64 admin ではない、endpoint selection 機構が要件を満たさない等。
- `Fail` / stage error: build、sign、install、probe、artifact shape、cleanup の失敗。

## ローカル検証

provisioned driver install は local では実行しない。local で許可するのは次である。

- PowerShell parser による script 構文検査。
- workflow YAML parse と actionlint。
- comparison merger の synthetic artifact smoke test。
- `Get-UscBuildSurface` の MSBuild host selection smoke。
- `signtool.exe` candidate の PE machine type 分類と x64 優先/x86 fallback/incompatible fail-closed selection smoke。
- endpoint selection selftest（`-SelfTest`: valid unique / run 47131038717 artifact shape / artifact render set / localized prefix / 旧 friendly name 拒否 / headphone 拒否 / capture direction 拒否 / wrong parent 拒否 / duplicate ambiguous）と、live MMDevice endpoint に対する registry property extraction + fail-closed selection smoke。
- `mise run fmt-check`、`mise run check ruviform-audio-test`、`mise run lint ruviform-audio-test`、`mise run test ruviform-audio-test`。

branch SHA の manual workflow artifact を比較実測の証拠に使う。統合受入には merge 後の対象 SHA の CI 証拠を要する。
