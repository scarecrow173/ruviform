# tools/testsigned-driver/ — 仮想ドライバー検証の共有ヘルパー

`virtual-audio-driver-probe` と `upstream-sysvad-comparison` が利用する。
最小 null driver のインストール調査（#961）専用の Workflow は退役済み。

| ファイル | 役割 |
| --- | --- |
| `probe-stage.ps1` | workflow の各 step が dot-source する stage 記録ヘルパ。`Out-Probe`（生ログ tee）・`Add-StageRecord`/`Get-StageStatus`（stage↔status の JSON 記録 — `ok`/`absent`/`blocked`/`not_run`/`error`）・`Set-ProbeState`/`Get-ProbeState`（証明書 thumbprint・published INF 名・devnode instance id の stage 間受け渡し）・`Find-Tool`（PATH → `Windows Kits\10\bin` 探索）。 |
| `TestDevice.ps1` | root-enumerated devnode の作成・driver 結合・削除。runner に `devcon` が absentのため、`devcon install` 相当を setupapi/newdev の P/Invoke（`SetupDiCreateDeviceInfo` → `DIF_REGISTERDEVICE` → `newdev!UpdateDriverForPlugAndPlayDevices`）で実装する。`-Action remove` は `DiUninstallDevice` 経路、`-Action eject` は SurpriseRemovalOK device 向けの `CM_Request_Device_Eject` 経路で、veto/failure 時も capability bitmask・CONFIGRET・veto detail を出力してから fail-closed に終了する。cleanup/uninstall は `remove` を authoritative に使う。 |

## 実行前提

これらの script が署名・証明書 store への書き込み・driver install を行うのは
**GitHub-hosted runner の job 内だけ**。workflow は `workflow_dispatch`
専用で、testsigning=Yes・Secure Boot OFF は出荷状態として確定済みのため
`bcdedit` 設定や再起動は行わない（job 内 reboot は runner session を
kill する）。
worker ホストでの実行は禁止（ローカル検証は構文確認まで）。
