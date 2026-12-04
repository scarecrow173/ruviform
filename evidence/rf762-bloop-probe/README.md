# rf762 BLOOP hosted runner probe の証跡

対象は rf762 における Windows MIDI Services Basic Loopback（BLOOP）を GitHub-hosted runner で使えるかを調べた一回限りの probe である。このディレクトリは、probe branch `probe/bloop-hosted-runner` の commit `250c0bebbd544d2adad8a8bd3aaa8a308779313d` に残っていた証拠を main に保全したものである。

## 判定

| 対象 | 判定 | 証跡 |
| --- | --- | --- |
| `windows-latest` の Windows Server 2025 x64 | INFEASIBLE | [verdict-x64.md](verdict-x64.md) |
| `windows-11-arm` の Windows 11 ARM64 | FEASIBLE | [verdict-arm.md](verdict-arm.md) |

x64 Server では in-box の `midisrv` がなく、配布 bundle の導入も service を起動できず失敗した。ARM64 の client Windows 11 では service、bundle 導入、BLOOP 作成、WinMM 往復まで確認できた。これらは製品テストの受入判定ではなく、rf762 の runner 要件を決めるための環境実測である。

## 構成

- [verdict-x64.md](verdict-x64.md): x64 Server probe の判定。元の probe branch に `verdict.md` が残っていなかったため、run log と installer log から再構成した。
- [plan-arm.md](plan-arm.md) / [verdict-arm.md](verdict-arm.md) / [actions-arm.jsonl](actions-arm.jsonl): ARM64 probe の計画、判定、実行履歴。
- [WinMmProbe.cs](WinMmProbe.cs) / [WinMmProbe.csproj](WinMmProbe.csproj): ARM64 native と x64 emulation の WinMM 往復に使った probe ソース。
- `x64-*.txt`: x64 Server probe の runner 出力と installer log の抜粋。GitHub artifact の保存期限に依存しないように、判定に使う生出力だけを残した。
- [workflows/probe-bloop.yml](workflows/probe-bloop.yml) / [workflows/probe-bloop-arm.yml](workflows/probe-bloop-arm.yml): probe 実行時の workflow snapshot。記録用であり、active な CI lane ではない。

workflow を再実行する必要が生じた場合は、現在の `.github/workflows/midi-reference-comparison.yml` と `.github/workflows/virtual-endpoint-probe.yml` を先に確認する。この snapshot をそのまま `.github/workflows/` に戻すと、完了済みの一回限りの lane が再登録される。
