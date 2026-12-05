---
id: "TSPEC-Rf1118CloseoutReassessment03"
type: "test-spec"
status: "proposed"
title: "rf#1118 closeout 再評価 3 テスト仕様"
created: "2026-12-05"
updated: "2026-12-05"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-closeout-reassessment-3.md"
  references:
    - "docs/designs/rf1118-closeout-reassessment-3.md"
    - "evidence/rf1118/closeout-reassessment-3.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 3 テスト仕様

## 検証の目的

この slice が evidence/docs 差分として完結していることを確認する。製品検証を再実行するのではなく、監査に使った artifact、SHA chain、文書構造、差分範囲が要件どおりであることを検証する。

## 検証範囲

対象は次の新規ファイルである。

- `evidence/rf1118/closeout-reassessment-3.md`
- `evidence/rf1118/closeout-reassessment-3-artifact-audit.json`
- `docs/specs/rf1118-closeout-reassessment-3.md`
- `docs/designs/rf1118-closeout-reassessment-3.md`
- `docs/test-specs/rf1118-closeout-reassessment-3.md`
- `docs/impl/ir/rf1118-closeout-reassessment-3.md`
- `docs/impl/exp/rf1118-closeout-reassessment-3.md`

production code、driver、tools、workflow、consumer repository、docs index は検証対象の変更として含めない。

## テストマトリクス

| ID | 観点 | 方法 | 期待結果 | 実行結果 |
| --- | --- | --- | --- | --- |
| TEST-Rf1118CloseoutReassessment03-01 | SHA chain | `git merge-base --is-ancestor 8ed7cd7d 543dced7` | exit 0 | 実施済み。exit 0 |
| TEST-Rf1118CloseoutReassessment03-02 | production diff | `git diff --name-only 8ed7cd7d..543dced7 -- crates/` | 出力なし | 実施済み。exit 0、出力なし |
| TEST-Rf1118CloseoutReassessment03-03 | non-`crates/` 分類 | `git diff --name-status 8ed7cd7d..543dced7` | 全変更を分類できる | 実施済み。82 ファイルを workflow/ci/docs/drivers/evidence/mise/tools/ui に分類 |
| TEST-Rf1118CloseoutReassessment03-04 | Actions chain | `gh api .../actions/runs?head_sha=<SHA>` | pin と merge commit の run 件数を取得できる | 実施済み。pin 2 件、merge exact-SHA 0 件 |
| TEST-Rf1118CloseoutReassessment03-05 | artifact 照合 | `gh run download` と JSON 読取 | run ID、artifact ID、tuple、lane、case verdict を抽出できる | 実施済み。結果は `closeout-reassessment-3-artifact-audit.json` |
| TEST-Rf1118CloseoutReassessment03-06 | docs/evidence 軽量検査 | `mise exec -- prek run --files <変更ファイル>` | exit 0 | 実施済み。exit 0。対象外 hook は skip |
| TEST-Rf1118CloseoutReassessment03-07 | 差分範囲 | `git status --short` / `git diff --check` / 一時 Python による front matter・link・JSON 検査 | 意図した evidence/docs のみ。空白 error なし。front matter と relative link を解釈できる | 実施済み。`git diff --check` exit 0。差分は新規 7 ファイルのみ。補助 Python 検査 Pass |

## 非対象の検証

- Workspace 全体 build/test: NotApplicable。変更は evidence/docs のみで、製品コードを変更しない。
- 追加 EXT-L3: NotRun。rf#1186/rf#1191 の fresh EXT-L3 evidence を転記する slice であり、新規 workflow dispatch は行わない。
- Consumer 実行: NotRun。consumer-verify run 47486605668 の artifact を照合するだけである。
- upstream driver build: NotRun。upstream SysVAD 比較は既存 evidence の監査対象であり、再構築しない。
- Formal Verification: NotApplicable。proof target、formal harness、依存、検証境界を変更しない。

## 判定基準

この slice の Pass は、文書と監査 artifact が差分範囲どおりに作成され、軽量検査を通過することを意味する。Issue #1118 の製品受入そのものをローカル検証で証明するものではない。統合検証は merge 後の対象 SHA に対する CI/Daily CI evidence が担う。

実行していない項目は Pass と書かない。特に merge commit `543dced7` exact-SHA CI、consumer GUI real window、plugin native dock、macOS lane、positive overflow injection capability、open-stream typed invalidation capability は、それぞれ NotRun/Unsupported/別 gate のまま残す。

## トレーサビリティ

- 要件: `REQ-Rf1118CloseoutReassessment03-01`〜`03`
- 設計: `DES-Rf1118CloseoutReassessment03-01`〜`03`
- 最終 evidence: `evidence/rf1118/closeout-reassessment-3.md`
- 機械可読 artifact 照合: `evidence/rf1118/closeout-reassessment-3-artifact-audit.json`
