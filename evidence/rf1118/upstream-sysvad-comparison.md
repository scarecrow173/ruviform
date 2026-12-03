# rf#1118 upstream SysVAD bounded comparison evidence

Refs #1118

## この evidence の位置づけ

本書は upstream SysVAD bounded comparison slice の実装・ローカル検証証跡である。provisioned EXT-L3 comparison の Pass 証拠ではない。manual workflow 実走は merge 後に Coordinator が行い、その run artifact が正式な EXT-L3 evidence になる。

現時点の comparison verdict は `NotRun` である。理由は、両 leg の provisioned artifact がまだ存在しないためであり、比較不能な結果を Pass にしていない。

## 実装済み artifact 経路

- `.github/workflows/upstream-sysvad-comparison.yml`: `workflow_dispatch` 専用、Windows Server 2025 x64、RVF control leg → upstream SysVAD leg → comparison merge の sequential lane。
- `tools/virtual-audio-driver/Invoke-RvfCpalControlLeg.ps1`: 既存 RVF provisioning primitive を使う control leg orchestrator。
- `tools/virtual-audio-driver/Invoke-UpstreamSysVadComparison.ps1`: upstream pinned source build/sign/install/probe/cleanup primitive。
- `tools/virtual-audio-driver/Compare-RvfUpstreamCpalArtifacts.ps1`: RVF/upstream summary/events から comparison JSON/Markdown を生成する照合器。
- `crates/ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs`: case subset、endpoint exact/hint selection、comparison leg metadata の診断入力。

外部 prebuilt binary は commit/download していない。upstream source は workflow 実行時に pinned commit `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` として job 内一時領域へ sparse checkout する。

## upstream source acquisition smoke

ローカルで workflow と同じ手順の clone/sparse checkout/submodule 初期化を一時領域へ実行した。結果は exit 0 で、次を確認した。

- upstream HEAD: `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69`
- `wil` submodule: `3c00e7f1d8cf9930bbb8e5be3ef0df65c84e8928`
- `LICENSE`、`audio/sysvad/sysvad.sln`、`wil/include/wil/resource.h` の存在

生ログ: `evidence/rf1118/upstream-sysvad-comparison/upstream-source-acquire-smoke.txt`

これは source acquisition の再現性確認であり、driver build の成功証拠ではない。local host には `WindowsKernelModeDriver10.0` toolset がなく、以前の補助 build 試行は MSB8020 で compiler へ到達しなかった。workflow では GitHub-hosted runner 上で WDK install を行う。

## local environment guard evidence

`Invoke-UpstreamSysVadComparison.ps1` を local Windows 11/非 admin 環境で dry-run した。結果は exit 1、environment stage `blocked` / detail `UNSUPPORTED_ENVIRONMENT` だった。cleanup stage は OS mutation がなかったため service restart を行わず `ok` だった。

- state: `evidence/rf1118/upstream-sysvad-comparison/local-environment-guard-state.json`
- log: `evidence/rf1118/upstream-sysvad-comparison/local-environment-guard.txt`

これは local/self-hosted mutation を拒否する guard の確認であり、provisioned runner の unsupported 判定ではない。

## comparison merger smoke

synthetic summary/event artifact 3 case ずつで `Compare-RvfUpstreamCpalArtifacts.ps1` を実行した。

- 両 leg そろった synthetic input: exit 0、`comparison_status=Pass`、JSON/Markdown 生成。
- artifact 欠測 input: exit 1、`comparison_status=NotRun`、各 case/leg が欠測として表に残る。

synthetic input は実測 artifact ではないため repo へ fixture として残していない。ここでの `Pass` は merger が artifact acquisition 判定を出力できることの確認であり、RVF/upstream 実測比較の Pass ではない。

## bounded case mapping

比較 case は `r01-control` / `r03-post8_47ms` / `r08-cpal-raw` の 3 本である。タスク上の `R08-idle-recovery` は既存 case matrix に存在しないため、観測を無制限化せず既存 R08 raw baseline `r08-cpal-raw` へ conservative mapping した。厳密な idle-recovery trigger 再現ではない。

## ローカル検証（canonical = mise）

最終変更後に実行した結果は次のとおり。

| 検証 | 結果 |
| --- | --- |
| `mise run fmt-check` | exit 0 |
| `mise run check ruviform-audio-test` | exit 0 |
| `mise run lint ruviform-audio-test` | exit 0 |
| `mise run test ruviform-audio-test` | exit 0（cpal probe target の追加 unit test を含む） |

workflow/script 検査:

| 検証 | 結果 |
| --- | --- |
| `mise exec -- actionlint .github/workflows/upstream-sysvad-comparison.yml` | exit 0 |
| workflow YAML parse（Python `yaml.safe_load`） | ok |
| PowerShell parser: `Invoke-UpstreamSysVadComparison.ps1` | parse ok |
| PowerShell parser: `Invoke-RvfCpalControlLeg.ps1` | parse ok |
| PowerShell parser: `Compare-RvfUpstreamCpalArtifacts.ps1` | parse ok |

## 未実施 / NotRun

- upstream SysVAD source build on GitHub-hosted runner: `NotRun`。merge 後 manual workflow で実施。
- upstream SysVAD install/endpoint readiness/cleanup: `NotRun`。同上。
- RVF/upstream bounded 3 case 実測と comparison table: `NotRun`。両 leg artifact 未取得。
- xrun/device-loss fault 観測: `NotRun`。本 slice の非目標。

## close 判定への影響

本 slice は upstream comparison の実行経路と fail-closed artifact schema を整備したが、provisioned run 未実施のため closeout evaluation の upstream comparison verdict を `Pass` に変えない。merge 後 run が完走すれば `rvf-upstream-comparison.json` に RVF/upstream 比較表と raw/adapter regression 判定が入る。build または provisioning が成立しない場合は state JSON の stage 単位 blocked/error/unsupported 情報が残る。
