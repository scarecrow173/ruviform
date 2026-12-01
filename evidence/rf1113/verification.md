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

`NotRun`。対象 SHA の workflow artifact を回収した時点で、開始前後の SCM 状態、factory の出自、BLOOP 作成および WinMM の結果を記録する。

現時点では `scarecrow173/ruviform#762` の hosted runner 要件を変更せず、独自 miniport driver の保守を継続する。WinMM 往復まで成立した場合も、置き換えの判断対象は当該 runner の MIDI 試験に限る。WASAPI や他の Windows SKU はこの試行では判定しない。
