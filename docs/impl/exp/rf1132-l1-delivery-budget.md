---
id: "IMPLEXP-Rf1132DeliveryBudget01"
type: "impl-experience"
status: "proposed"
title: "rf#1132 L1 delivery budget oracle 実装経験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/designs/rf1132-l1-delivery-budget.md"
metadata:
  issue: 1132
---

# rf#1132 L1 delivery budget oracle 実装経験記録

## 境界判断で効いたこと

「defined output」と「delivered」を分けることが中心だった。L1 は underrun でも silence や replay を返せるため、PCM が defined であるだけでは delivery evidence にならない。rf#1129 の provenance を oracle の入口にすると、この混同を避けられた。

backpressure と starvation も欠損総数では分けられない。`SubmitDropped` は child へ行く前の bounded loss、`Missing` は child 側へ入った work が戻らない欠損なので、attribution を verdict から分ける設計が必要だった。

## テストで効いたこと

hung-child negative test は wall-clock の遅さを見るより、slot 占有と submit drop の構造を見る方が安定する。最初の 3 submit が `Missing`、後続が `SubmitDropped` になるため、両者が同時に存在しても starvation attribution を `Missing` budget 超過へ結び付けられる。

pipeline barrier は production pacing ではなく test ordering primitive として扱う必要がある。この区別を明確にすると、positive fixture を deterministic にしつつ production scheduler へ timing assumption を持ち込まずに済む。

## 残りの注意点

`ProcessOutcomeReport.start` は物理 call position であり、source sequence ではない。固定長 engine の除算補正は簡単だが、可変長 engine では ledger が必要である。lookahead correction を忘れると、正しい delivery でも sequence mismatch のように見える。

real ABI lane の counter 近似は rf#1129 provenance ほど細かくない。rf#1125 origin case の移行には足りるが、今後さらに細かい attribution が必要なら bridge/consumer 側で `ProcessOutcomeReport` を使う検証を追加すべきである。
