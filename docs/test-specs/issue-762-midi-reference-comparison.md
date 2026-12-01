# MIDI ループバック比較テスト仕様（rf762）

対象は[比較仕様](../specs/issue-762-midi-reference-comparison.md)の手動 lane であり、製品の受入テストではない。

| 検証 | 期待観測 |
| --- | --- |
| Workflow 構成 | `actionlint` と `mise run test-ci-daily` が成功する。`workflow_dispatch` のみで起動し、`ci-summary` や必須 CI とは独立する。 |
| Rust verifier | `mise run test ruviform-midi-device` が成功する。ローカルで対象ポートがなければ実デバイスの実行結果は未確認。 |
| 観測 JSON | `pwsh -NoProfile -File tools/midi-reference/Test-Observation.ps1` が成功する。payload 数と順序、負の tick 差、異なる domain、証拠がない場合を区別する。 |
| 同一コミットの実測 | 3 対象を別行に出力する。確認済みの行は、対象プロセス、両方向 1 ポート、4 件の配送と順序、domain・provenance・単調性を記録する。 |
| 後処理 | 削除処理が成功し、再列挙で対象名の入力・出力とも 0 件になる。対象プロセスを起動できなければ、そのプロセスでの不在は未確認。 |
| 比較成果物 | `comparison.json` と `comparison.md` が一致し、主表が x64 2 件、補助表が ARM64 1 件になる。結果の差だけで workflow は失敗しない。 |

固定期待値は既存 Rust テストのイベント定義とする。実行順と上限は[事前計画](../../evidence/rf762/plan.md)に従い、同時に複数の run を発射しない。
