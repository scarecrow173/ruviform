---
id: "IMPLEXP-Rf1034CloseoutReassessment01"
type: "impl-exp"
status: "proposed"
title: "rf#1034 closeout evidence reassessment 実験・検証報告"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/impl/ir/rf1034-closeout-reassessment.md"
  references:
    - "docs/test-specs/rf1034-closeout-reassessment.md"
    - "evidence/rf1034/closeout-reassessment.md"
metadata:
  issue: 1034
---

# rf#1034 closeout evidence reassessment 実験・検証報告

## 実験/audit の性質

本 slice は追加測定ではなく evidence audit である。新規 EXT-L3 run、driver build、consumer test、production test は実行していない。artifact audit と文書検証を分けて記録する。

## artifact audit

| 対象 | 方法 | 結果 |
| --- | --- | --- |
| Issue #1034 | `gh issue view 1034` | open。本文の 6 個の受入条件と、closeout が rf#1118 の原因特定・修正に依存するというコメントを確認。 |
| post-fix runs `47023326737` / `47024616213` | `gh run view` / `gh api .../artifacts` / artifact 展開 | success、SHA `68d89b6a9278003658c12850b59a25dabbd99424`。rf1034 baseline case は両 run とも `pass`、raw/effective/playback regressions 0。 |
| post-input-live runs `47046795838` / `47050204797` | 同上 | success、SHA `7937f6962e29c20724fcfa288d081b6cf7d12d1d`。rf1034 baseline case は両 run とも `pass`、raw/effective/playback regressions 0。input raw/effective regressions 0。 |
| adapter attribution run `46988650530` | artifact metadata と `evidence/rf1118/adapter-chunk-attribution.md` を照合 | SHA `00df0933ac1c60b84d361c015a4fe043965a3d37`、artifact `15663388268` digest `sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016`。 |
| WMI formal repro runs `46705258895` / `46712402863` | `gh run view` / artifact metadata | SHA `6f77f3df55caae62a4175ba47562dfe613411e7c`、artifact `15519500921` / `15521628871`。第 2 run が baseline `fail`、idx 155/285、effective 2。 |
| Full CI / consumer verify | `gh run view` / artifact metadata | run `47067357308` / `47084911327` は SHA `f9985c4c` で success。target SHA evidence としては使っていない。 |
| production差分確認 | `git diff --name-only f9985c4c..HEAD -- crates drivers vendor Cargo.toml Cargo.lock` | 0 件。CI 未実行の代替にはしていない。 |

## 文書検証

| 検証 | コマンド/方法 | 結果 |
| --- | --- | --- |
| 変更範囲 | `git status --porcelain` + scope check | **Pass**。変更は許可された 6 ファイルのみ。`crates/`、`drivers/`、`vendor/`、`.github/`、`Cargo.toml`、`Cargo.lock`、docs index への変更なし。 |
| 最新 main 取り込み確認 | `git fetch origin main` + `git rev-list --left-right --count HEAD...origin/main` | **Pass**。`0 0`。まだ commit 前の working tree であり、base は最新 `origin/main` `15a2d0ca` と一致。 |
| whitespace | `git diff --check` | **Pass**。exit 0。 |
| Markdown/front matter/リンク軽量確認 | Python front matter と相対リンク検査 | **Pass**。6 ファイルで必須 key と相対リンクを確認。 |
| formatting | `mise run fmt-check` | **Pass**。exit 0。docs-only のため compile/test ではない。 |
| repository hygiene | `mise exec -- prek run --files <6 files>` | **Pass**。exit 0。trailing whitespace/end-of-file/mixed line ending/private key 等。 |
| production code 非変更 | scope check | **Pass**。production code、driver、CPAL/vendor、workflow、consumer repository への変更なし。 |
| docs index 非編集 | scope check | **Pass**。`docs/**/README.md` への変更なし。 |
| Workspace build/test | 未実行 | **NotRun**。docs/evidence-only のため対象外。 |
| 追加 provisioned run/driver build/consumer test | 未実行 | **NotRun**。本 slice の非目標。 |

## acceptance verdict 要約

- Issue #1034 受入条件 1/2/3/4/5: Pass
- 受入条件 6: NotRun（close 対象 HEAD `15a2d0ca` の canonical CI/mise lane evidence は未取得）
- strict close: 現時点では不可

詳細な根拠は `evidence/rf1034/closeout-reassessment.md` を正本とする。
