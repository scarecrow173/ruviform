---
id: "SPEC-Rf1118CloseoutReassessment02"
type: "spec"
status: "proposed"
title: "rf#1118 closeout 再評価 2 の仕様"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-closeout-reassessment-2.md"
  references:
    - "POLICIES.md"
    - "evidence/rf1118/closeout-reassessment-2.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 2 の仕様

Issue #1118 の closeout に必要な証跡を、現行 main と、対象 SHA を特定できる既存の PR および実行記録に照合する。対象は初回再評価後の Native WASAPI 比較、xrun、device loss、PnP と PortCls の相関、再作成時の `STATUS_DEVICE_BUSY` の帰属。

## 成果物の受入条件

1. Issue 本文の全 8 条件について、要求状態、判定、実測の範囲、残る欠測を記録する。
2. upstream 比較、input path、3OS と両 Consumer、xrun、device loss、busy の解消状況を示す。xrun と device loss では、製品契約、注入の到達、観測の到達をそれぞれ判定する。
3. close 可否を判定し、各 blocking row に必要な証跡と責任主体を記載する。

文書と既存証跡の照合を対象とする。製品の実走と Issue の管理は既存の担当範囲に従う。[Issue 本文](https://github.com/scarecrow173/ruviform/issues/1118)・[POLICIES.md](../../POLICIES.md)・[照合表](../../evidence/rf1118/closeout-reassessment-2.md)
