# WMS app-local probe の証跡

## Microsoft 配布物

[inbox-preview-11](https://github.com/microsoft/MIDI/releases/tag/inbox-preview-11) の `Windows.Devices.Midi2.0.99.92-preview.11.nupkg` を取得し、公式 release asset の digest に一致することを確認した。

| ファイル | SHA-256 |
| --- | --- |
| `Windows.Devices.Midi2.0.99.92-preview.11.nupkg` | `13afc6e6da2adac309ab8c174352f46f1c0ebe2d79e65475bd6274defb73df74` |
| `ref/native/Windows.Devices.Midi2.winmd` | `49ab3bbe0954bf4f4d0d1ab933564974495762a11b9b02602f493c6c755c47bc` |
| `runtimes/win-arm64/native/Windows.Devices.Midi2.dll` | `f47ede35e64c7ec50c435d7dadfc7f83d142c99ad571f65b0be248149265992d` |
| `runtimes/win-x64/native/Windows.Devices.Midi2.dll` | `db3544cac751f174da338fb43e754974a067432ce30ece9845cfcf3b3daa4cdc` |
| 上記 2 runtime の `Windows.Devices.Midi2.pri`（同一） | `d04a030d84c77c6be8c0f2018a6d70fcd142ab5c940644b74223523f975da9fa` |

`.nuspec` のライセンス式は `MIT`、`requireLicenseAcceptance` は `false`。これとは別に、[Preview 11 の go-live agreement](https://github.com/microsoft/MIDI/releases/tag/inbox-preview-11#developer-go-live-agreement) は製品で API を配布する場合に、in-box 移行時に DLL を除去できる更新手段、後続プレビューへの追従、利用者へのプレビュー明示、Windows 11 25H2 未満への配布禁止、不具合報告と調査協力、正式版への更新周知を求める。`.pri` は DLL と同時に配置する。プレビューの API と in-box API / service transport の互換は保証されない。この試行では Microsoft バイナリを runner 内でのみ使い、製品配布への採用を判断しない。

`win-arm64/native` は同梱 `build/native/Windows.Devices.Midi2.targets` が ARM64 と ARM64EC の両方に選ぶ配布先であり、ARM64EC 指定を ARM64X 用の `arm64` に変換する。サンプルは同じ Preview 11 の `loopback-basic-endpoints-winmm` を参照した。PE machine `0xaa64` だけでは hybrid 部分の構成を判定しない。対象は、この DLL が native ARM64 の実行ファイルで使えるかどうかである。

## Hosted 実測

[手動 run 46601905316、attempt 1](https://github.com/scarecrow173/ruviform/actions/runs/46601905316)、対象 SHA `dcd94c82f7db13ee45984e2b356fa0b17e5a2fff`。両 leg が同じ pin の配布物を検証し、Microsoft Visual Studio 2026 v18.12.1 でビルドした。artifact は [ARM64](https://github.com/scarecrow173/ruviform/actions/runs/46601905316/artifacts/15464026954) と [Server](https://github.com/scarecrow173/ruviform/actions/runs/46601905316/artifacts/15464825234)。

| 環境 | クライアント | WMS route |
| --- | --- | --- |
| [`windows-11-arm`](wms-applocal-windows-11-arm.txt)、Windows 11 Enterprise 26200、image `20261123.225.2` | `Pass`。実行ファイルと DLL の PE machine は `0xaa64`、実プロセスは ARM64。x64 エミュレーションなしで factory を取得し、`IsSystemProvided=false` と隣接 DLL のロードを確認した。 | `start=Pass`。`EnsureServiceAvailable=true`、`midisrv` は `Stopped` (1) から `Running` (4) に遷移した。`transport=Fail`。`IsTransportAvailable()` が `false` を返し、作成、WinMM、往復、削除は `NotRun`。 |
| [`windows-2025`](wms-applocal-windows-2025.txt)、Windows Server 2025 Datacenter 26100、image `20261123.321.1` | `Pass`。x64 の実プロセスで factory を取得し、`IsSystemProvided=false` と隣接 DLL のロードを確認した。 | 対照は `Pass`。`sc.exe query midisrv` とプロセス内 SCM 照会がともに `1060`（サービス不在）。WMS route は `NotRun`。 |

両環境で `probe_exit=1`、`script_exit=1`。非必須ジョブは測定ログを正常に採取したため成功したが、WMS route の成功を示すものではない。Preview 11 の `IsTransportAvailable()` は [BLOOP の transport ID を照合し、照会例外も `false` に変換する](https://github.com/microsoft/MIDI/blob/inbox-preview-11/src/in-box/Client/WinRT/core/MidiBasicLoopbackManager.cpp)。今回の `false` だけでは、BLOOP が未登録なのか、プレビューと in-box transport の組合せで照会に失敗したのかは区別できない。

## ローカル検証

Windows x64 build 26300 で `mise run fmt-check`、`mise run check ruviform-midi-device`、`mise run lint ruviform-midi-device`、`mise run test ruviform-midi-device`、`mise exec -- actionlint .github/workflows/virtual-endpoint-probe.yml` はすべて exit 0。Rust テストは 29 件成功、manual opt-in 6 件は未実行。`tools/wms-applocal/run.ps1 -Architecture x64 -BuildOnly` は exit 0、配布物の pin 検証、projection 生成、ビルドが成功した。ローカルの runtime は `NotRun`。

## Runner 要件への影響

配布クライアントだけで ARM64 runner の WMS サービスまで到達したが、BLOOP で停止した。`scarecrow173/ruviform#762` の MIDI 要件をこの hosted image で代替できる証拠は得られていない。既存の独自 miniport driver 経路は維持する。今後 BLOOP を利用できる in-box image が得られた場合は、WinMM 往復まで再計測し、仮想 MIDI 試験に限って置き換えを再評価する。WASAPI や他の Windows SKU については判断しない。
