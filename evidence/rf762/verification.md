# rf762 検証記録

## ローカル検証（Windows x64）

| 検証 | 結果 |
| --- | --- |
| mise 管理の `actionlint .github/workflows/midi-reference-comparison.yml` | Pass |
| `mise run test-ci-daily` | Pass（113 件）。全 workflow の PR/push trigger 禁止契約を含む。 |
| `mise run fmt-check` と `mise run lint ruviform-midi-device` | Pass |
| `mise run test ruviform-midi-device` | Pass（29 件、実デバイス opt-in 6 件は実行対象外）。 |
| `tools/midi-reference/Test-Observation.ps1` | Pass。固定入力から配送・順序・stamp の判定を検証した。 |
| 指定名での実 WinMM 列挙 | x64 Rust テストで入力・出力とも 0 件。往復は未実施。 |
| 比較器の成果物欠落経路 | 主表・補助表の全対象が `unconfirmed` となり、JSON/Markdown を生成した。 |

## Hosted 検証

本 workflow の実行結果を記録するまでは、各対象の 4 メッセージ往復、stamp、cleanup とも未確認とする。先行 BLOOP プローブおよび rf1002 の結果は、このレーンの同一 SHA の結果ではない。
