# BLOOP x64 Server プローブ判定

**INFEASIBLE** — GitHub-hosted `windows-latest` の Windows Server 2025 x64 では、in-box の `midisrv` が存在せず、Microsoft の x64 Tools/Transports bundle を導入しても BLOOP を利用できる状態に達しなかった。対象は rf762 の仮想 MIDI port 実現性であり、製品テストの受入判定ではない。

## 実行環境と対象 run

- Windows Server 2025 Datacenter、バージョン `10.0.26100`、build `26100.33828`、Server SKU `8`、`ProductType=3`、x64。
- runner image `win25-vs2026`、version `20261123.321.1`、PowerShell `7.6.10`。
- [run 46697016154](https://github.com/scarecrow173/ruviform/actions/runs/46697016154)、attempt 1、SHA `9896065b8af2b5a79c4b66a270867247d3e030d3`。
- [run 46697507275](https://github.com/scarecrow173/ruviform/actions/runs/46697507275)、attempt 1、SHA `3e66dc4dcd8585340b46690f2e3acc1d3290cc30`。

## 観測結果

| 検証 | 結果 | 実測 |
| --- | --- | --- |
| in-box service の存在 | Fail | `Get-Service midisrv` は service 不在、`sc.exe query midisrv` は `OpenService FAILED 1060`、`HKLM:\SYSTEM\CurrentControlSet\Services\midisrv` は absent。導入前の WinMM は入力 0 / 出力 1。生の出力は [x64-h1-service.txt](x64-h1-service.txt) と [x64-h1-winmm.txt](x64-h1-winmm.txt)。 |
| x64 Tools bundle の導入 | Pass | `Windows.MIDI.Services.Tools.0.99.103-preview.14-x64.exe` の SHA-256 は `322DA52AFA97898183AF145C7775F19A733C2C2A7B0AA3E568DBE83A76666141`。Authenticode は Valid、署名者は `CN=Pete Brown`。`/install /quiet /norestart` の終了コードは `0`。 |
| x64 Transports bundle の導入 | Fail | `Windows.MIDI.Services.Transports.1.0.52-preview.14-x64.exe` の SHA-256 は `674B753AC21BD03535DC6F0CAE9542D143A353804192284D5CD194F44BE07242`。Authenticode は Valid、署名者は `CN=Pete Brown`。`/install /quiet /norestart` の終了コードは `1603`。bundle の hash と終了コードは [x64-h2-install-summary.txt](x64-h2-install-summary.txt)。 |
| 失敗原因の特定 | 特定 | MSI log に `StopMidiService: midisrv is not installed.` と `Error 1920. Service 'midisrv' (midisrv) failed to start.` が記録された。`InstallFinalize` は return value 3、installer status は 1603。抜粋は [x64-transports-install-log-excerpts.txt](x64-transports-install-log-excerpts.txt)。 |
| 導入後の service 起動 | NotRun | 導入後も `sc.exe query midisrv` は `OpenService FAILED 1060`、`sc.exe exit=1060`。`midi.exe` は `C:\Program Files\Windows MIDI Services\Tools\midi.exe` に置かれたが、service 不在のため activation と console enumeration は実行しなかった。生の出力は [x64-h3-activation.txt](x64-h3-activation.txt)。 |

## 判定根拠

BLOOP Transports は `midisrv` に対する transport plugin であり、service そのものを配布する bundle ではない。run 46697507275 の installer log は、custom action が `midisrv is not installed` を記録した後、MSI の ServiceControl が `midisrv` の起動に失敗したことを示す。したがって、この hosted Windows Server 2025 image では bundle の導入だけでは BLOOP を作成できない。

この判定は x64 Server image に限る。client Windows 11 ARM64 では service が存在し、BLOOP の作成と WinMM 往復まで確認できた。ARM64 側の結果は [verdict-arm.md](verdict-arm.md) を参照する。

## rf762 への影響

`windows-latest` の x64 Server runner を使って rf762 の WinMM 仮想 MIDI port 要件を満たすことはできない。MIDI 系統は client Windows 11 を持つ `windows-11-arm` runner で検証できる。ただし audio 系統は別問題であり、Windows on Arm は kernel driver をエミュレートしないため、VB-CABLE 等の x64 ドライバーを ARM runner で使えない。audio 系統は x64 self-hosted runner か ARM 対応の仮想 audio 方式を別途決める必要がある。
