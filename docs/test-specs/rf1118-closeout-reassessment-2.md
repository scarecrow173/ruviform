---
id: "TSPEC-Rf1118CloseoutReassessment02"
type: "test-spec"
status: "proposed"
title: "rf#1118 closeout 再評価 2 の検証仕様"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-closeout-reassessment-2.md"
  references:
    - "docs/designs/rf1118-closeout-reassessment-2.md"
    - "evidence/rf1118/closeout-reassessment-2.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 2 の検証仕様

| ID | 確認内容 | 成功条件 |
| --- | --- | --- |
| T1 | Issue 本文、merge SHA、既存 evidence、Actions artifact を照合 | Issue の 8 条件すべてに判定と出典があり、対象 SHA と観測範囲を追跡できる。 |
| T2 | upstream、input、3OS、Consumer、xrun、device loss、busy を照合 | 12 行の比較表は取得証跡として評価する。stall xrun と rf1009 positive は個別判定し、device loss の注入、観測、復旧の状態を記録する。 |
| T3 | close 可否を照合 | 必須の未達ごとに必要な証跡、実行環境、責任主体があり、Deferred と製品固有受入の所在を追跡できる。 |
| T4 | 差分、Markdown、front matter、リンクを確認 | 追加対象だけが差分に含まれ、一意な文書 ID、型と関係、リンク先、Markdown 構造を検査できる。 |

T1〜T3 は既存証跡の読み取りで検証する。T4 は Windows のローカル環境で実行する。[検証結果](../impl/exp/rf1118-closeout-reassessment-2.md)
