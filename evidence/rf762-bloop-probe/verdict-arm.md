# BLOOP ARM64 プローブ判定

**FEASIBLE** — GitHub-hosted `windows-11-arm` で Windows MIDI Services の
BLOOP を CLI で作成し、ARM64 ネイティブと x64 エミュレーションの両方で、
WinMM から同名ポートを列挙して MIDI メッセージを往復できた。対象は
rf629 の仮想 MIDI ポートの実現性であり、製品テストの受入判定ではない。

## 実行環境

- Windows 11 Enterprise 25H2、ビルド `26200.9974`、Client (`ProductType=1`、SKU `4`)、ARM64。
- runner image `win11-vs2026-arm64` `20261123.225.2`。PowerShell `7.6.10` は ARM64 ネイティブ。
- 判定対象: 2026-12-01 UTC の [run 46707964813](https://github.com/scarecrow173/ruviform/actions/runs/46707964813)、attempt 1、SHA `6f634835d1b1394047c5464a0aee38b292312c58`。
- [bloop-arm artifact](https://github.com/scarecrow173/ruviform/actions/runs/46707964813/artifacts/15518799565) にインストーラ、列挙、送受信のログを収録。コマンドと判定履歴は [actions-arm.jsonl](actions-arm.jsonl)。

## H1'–H5' の結果

| 仮説 | 判定 | 実測 |
| --- | --- | --- |
| H1' サービスの存在と有効化 | Pass | `Get-Service midisrv` は `Manual` / `Stopped`、SCM query は `0`、レジストリは `Start=3`、`ImagePath=C:\Windows\system32\midisrv.exe`。導入前の WinMM は入力 0 / 出力 1。サービスは無効化されていなかったため、FME・オプション機能・Velocity の変更は不要だった。 |
| H2' ARM64 パッケージの無人導入 | Pass | 管理者・対話セッション 2 で、Developer Mode の `AllowDevelopmentWithoutDevLicense` は導入前・設定後とも `1`。ARM64 Tools と BLOOP を含む Transports は [inbox-preview-14](https://github.com/microsoft/MIDI/releases/tag/inbox-preview-14) の SHA-256 と一致し、両方の Authenticode は `Valid`、署名者は `CN=Pete Brown`。`/install /quiet /norestart /log` で両バンドル終了コード `0`。子 MSI (`MidiServicesSdkSetup`、`MidiServicesConsoleSetup`、`MidiServicesPowerShellSetup`、`WindowsMIDIServicesTransportsSetup`) も `0x0`、再起動要求なし。非対話の Session 0 は未検証。 |
| H3' サービス起動と列挙 | Pass | 導入後の SCM query は `RUNNING`。`midi.exe enum ep --all --verbose` は General MIDI Synth や診断用エンドポイントを出力して `0`。`midi.exe api-mode get` の Effective Mode と SDK Reports はともに `Windows MIDI Services`。 |
| H4' BLOOP 作成と WinMM 列挙 | Pass | `midi.exe basic-loopback create --name "RF762 BLOOP Loopback" --unique-identifier e77e2b9442d34e9d8d9495bb2518d236` は `0`。Settings UI・設定ファイル編集・永続化なし。BLOOP の association ID は `229d905f-59c5-4034-b8fd-1f72f2555d04`。両アーキテクチャの WinMM で入力 ID `1`、出力 ID `2` が同名で列挙された（全体の入力 2 / 出力 3）。 |
| H5' WinMM 往復 | Pass | 別プロセスの送信側から `midiOutShortMsg` で送った 4 メッセージを、受信側の `MIM_DATA` コールバックで順序どおりに照合。両アーキテクチャで同じ 4 メッセージが一致し、受信タイムスタンプは増加した。 |

| WinMM メッセージ | 送信・受信の packed 値 | ARM64 受信 (ms) | x64 受信 (ms) |
| --- | --- | ---: | ---: |
| Note On | `0x643C90` | 146 | 259 |
| CC | `0x4001B0` | 209 | 323 |
| Pitch Bend | `0x5400E0` | 271 | 386 |
| Note Off | `0x403C80` | 335 | 450 |

タイムスタンプは各 WinMM 入力の開始を基準とする。送信側の時刻と共通の基準が
ないため、数値の差からレイテンシやエミュレーションの負荷は比較できない。
テスト後に `basic-loopback remove` で削除し、ARM64 WinMM の再列挙で
対象名の入力・出力がともに消えたことを確認した。`midisrv` を停止し、
バンドルの残りは使い捨て runner の破棄に委ねた。

## rf629 の受入範囲と x64 製品テスト

- rf629 の MIDI AC に対して、実 WinMM 仮想ポートの列挙、Note/CC/Pitch Bend の往復、順序、受信タイムスタンプの観測を示した。送信と受信は別プロセスで、受信側は実コールバックのデータを固定の期待値と比較した。
- `mise run test-midi-virtual-endpoint` と `mise run test-os-endpoint-wiring` は `NotRun`。Ruviform の本番バックエンド、同一プロセスでの入出力、Test Runtime/RunMetadata、障害・復旧、WASAPI、Consumer 受入はこのプローブで判定していない。
- C# の同一ソースを `win-arm64` と `win-x64` にビルドし、ARM64 OS 上で送信・受信の両プロセスがそれぞれ `Arm64` / `X64` であることをログで確認した。この WinMM 経路に `aarch64-pc-windows-msvc` への再ビルドは必須ではない。既存の `x86_64-pc-windows-msvc` 製品バイナリを使う場合は、同一アーキテクチャでロードする依存 DLL・プラグインを揃え、製品テストそのものを実走させる必要がある。ネイティブ性能や ARM64 製品の受入には `aarch64-pc-windows-msvc` での別測定が必要。OS 側には ARM64 バンドルを使い、[Windows on Arm はカーネルドライバーをエミュレートしない](https://learn.microsoft.com/en-us/windows/arm/add-arm-support)。

## 実行予算

| ARM 実走 | 結果 |
| --- | --- |
| [1: 46706552486](https://github.com/scarecrow173/ruviform/actions/runs/46706552486) | H1' でサービスの登録を確認。存在しない任意の `Parameters` キーを読んでスクリプトが止まり、WinMM 計測は未実施。 |
| [2: 46706903679](https://github.com/scarecrow173/ruviform/actions/runs/46706903679) | H1' を完了し、H2'・H3' が Pass。 |
| [3: 46707964813](https://github.com/scarecrow173/ruviform/actions/runs/46707964813) | 同じイメージで H1'–H3' を再確認し、H4'・H5' が両アーキテクチャで Pass。 |

3/5 回を使い、直列で終了した。round 1 の x64 Server probe は、元の
`verdict.md` が worktree と Git refs に残っていなかったため、run log と
installer log から [verdict-x64.md](verdict-x64.md) に再構成した。
x64 Server 2025 の結論は変更していない。
