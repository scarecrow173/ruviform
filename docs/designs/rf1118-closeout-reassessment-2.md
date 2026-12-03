---
id: "DESIGN-Rf1118CloseoutReassessment02"
type: "design"
status: "proposed"
title: "rf#1118 closeout 再評価 2 の設計"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-closeout-reassessment-2.md"
  references:
    - "evidence/rf1118/closeout-reassessment.md"
    - "evidence/rf1118/closeout-reassessment-2.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 2 の設計

各受入条件を、それを満たす最小の観測単位に分解する。Issue 本文の要求状態は Required とする。Deferred は適用条件がまだ成立していない項目や、Issue 本文で後続とされた範囲に適用する。

- 比較は driver × API × case を単位とする。各 leg の同一 stream 内で raw 時系列を評価し、別 stream 間では同じ回帰 event の相関を主張できない。取得、case の観測、製品判定は各証跡の対象に従う。
- xrun は刺激、driver trigger、adapter 入力、typed event、callback 再開を照合する。capture stall と rf1009 の通知抑止は刺激が異なるため、各 case の verdict を保つ。
- device loss は元の PnP devnode と MMDevice ID、live stream の HRESULT と typed event、解放と再作成、reopen を照合する。新 devnode の start failure と、元 stream の失効にはそれぞれ証跡が必要になる。
- 3OS は CI summary と checkout SHA を確認する。AudioLens と Synvelis では Ruviform rev と各 Consumer の resolved SHA、oracle と lane 状態を確認する。Headless の単体・統合テストで分類ロジックを検証できる。Windows EXT-L3 では仮想 endpoint を通る注入と復旧を確認する。

[判定根拠と責任主体](../../evidence/rf1118/closeout-reassessment-2.md)
