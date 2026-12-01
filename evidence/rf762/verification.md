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
| 比較器の成果物欠落経路 | leg がない場合は該当対象を `unconfirmed` とし、混在する fixture の観測値と tick 差を JSON/Markdown に保持した。 |

## Hosted 検証

[PR 1120](https://github.com/scarecrow173/ruviform/pull/1120) の実装 SHA `863fe4eb` を push した後、`gh workflow run midi-reference-comparison.yml --ref scarecrow173/rf762-midi-refcomp` を試みた。GitHub は `HTTP 404: workflow midi-reference-comparison.yml not found on the default branch` を返した。run は作成されておらず、事前計画の実走予算は 0/3 回の使用。

この workflow が既定ブランチに登録された後、[事前計画](plan.md)の 1 回目を実施する。現時点では各対象の 4 メッセージ往復、stamp、cleanup、および ARM 上の Rust x64 実行可否は未確認。先行 BLOOP プローブおよび rf1002 の結果は、このレーンの同一 SHA の結果ではない。
