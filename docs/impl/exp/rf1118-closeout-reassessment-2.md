---
id: "IMPLEXP-Rf1118CloseoutReassessment02"
type: "impl-exp"
status: "proposed"
title: "rf#1118 closeout 再評価 2 の検証記録"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/impl/ir/rf1118-closeout-reassessment-2.md"
  references:
    - "docs/test-specs/rf1118-closeout-reassessment-2.md"
    - "evidence/rf1118/closeout-reassessment-2.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 2 の検証記録

| ID | 環境と確認方法 | 結果 |
| --- | --- | --- |
| T1 | Windows x64。`gh issue view 1118`、`gh pr list --state merged`、`git log origin/main`、`gh run download` | 各 exit 0、Pass。Issue の 8 条件を照合。run ID と artifact は証跡本文に記録。 |
| T2 | Windows x64。展開した Actions artifact を Python で読み、comparison JSON、fault と rf1009 の case result、CI summary と Consumer tuple を確認 | exit 0、Pass。文書の照合結果。製品側の verdict は証跡の各行に記載。 |
| T3 | Windows x64。基準 SHA の `gh api "repos/scarecrow173/ruviform/actions/runs?head_sha=<SHA>"` と受入表・blocking rows を照合 | Pass。API は exit 0、基準 SHA の run 0 件。両 Consumer と 3OS の既存証拠は過去 SHA。 |
| T4 | Windows x64。`git diff --cached --check`、`uv run --no-project --with markdown-it-py --with pyyaml python -` による Markdown/front matter/リンクと差分範囲の検査、`mise exec -- prek run` | 各 exit 0、Pass。新規 6 ファイル、受入 8 行、blocking 6 行を確認。prek の対象外 hook は Skip。 |

追加の製品テスト、Windows EXT-L3、upstream driver build、3OS、Consumer、形式的検証はこの再評価では NotRun。ローカル確認は文書差分を対象とする。統合検証は merge 後の対象 SHA の CI 証跡で確認する。docs index は Coordinator が統合時に整備する。

[検証仕様](../../test-specs/rf1118-closeout-reassessment-2.md)・[照合した証跡](../../../evidence/rf1118/closeout-reassessment-2.md)
