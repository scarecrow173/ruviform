---
id: "SPEC-Rf1118CloseoutReassessment03"
type: "spec"
status: "proposed"
title: "rf#1118 closeout 再評価 3 要件"
created: "2026-12-05"
updated: "2026-12-05"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-closeout-reassessment-3.md"
  references:
    - "evidence/rf1118/closeout-reassessment-2.md"
    - "evidence/rf1118/closeout-reassessment-3.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 3 要件

## 目的

rf#1118 の closeout 判定材料を、2026-12-05 時点の evidence chain に照合して最終監査する。対象は Issue 本文の 8 受入条件と、`closeout-reassessment-2` で残った B-02a/B-02b/B-02c/B-03/B-04a/B-04b である。

この slice は evidence/bookkeeping である。close 操作そのもの、production code の修正、追加 EXT-L3、workflow dispatch、consumer repository の変更は目的に含めない。

## 背景

`closeout-reassessment-2` では条件 1〜6 を Pass とした一方で、positive xrun injection、open-stream device-loss invalidation、endpoint recovery、close target 3OS OS-L1、AudioLens/Synvelis consumer evidence が close blocking row として残った。

その後、rf#1186 は positive overflow injection を non-notification shared-mode capture の公開契約上の限界として formal Unsupported に分類して close された。rf#1191 は open-stream typed invalidation を formal Unsupported、manual clean reopen を中心とする recovery capability を Pass に分類して close された。consumer-verify run 47486605668 は、pin revision `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` に対する両 Consumer tuple を success で返した。

したがって、再評価の中心は新しい性能測定ではなく、これらの結果を Issue #1118 の受入条件へ正しく転記することである。`Unsupported` を `Pass` に繰り上げず、manual recovery を自動復旧に読み替えず、artifact 取得 success を製品受入 Pass に読み替えない。

## 適用範囲

### REQ-Rf1118CloseoutReassessment03-01: 受入条件と B-row の照合

Issue #1118 の 8 受入条件を、現行 evidence、Actions run、artifact、SHA chain に照合する。`closeout-reassessment-2` の全 B-row について、resolved、formal Unsupported accepted disposition、分離済み Consumer gate、residual NotRun のいずれかを明示する。

### REQ-Rf1118CloseoutReassessment03-02: close target SHA chain の独立検証

production integration target を Consumer pin revision lineage `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` とし、merge commit `543dced72218c93df510896a618024fe4eb80748` までの chain を独立検証する。少なくとも ancestor 関係、`crates/` diff、non-`crates/` 変更分類、両 SHA の Actions run 照会を記録する。

`crates/` diff がゼロでない場合、または ancestor 関係が成立しない場合は、推測で補わず blocking として扱う。`crates/` diff がゼロでも、merge commit exact-SHA CI の欠測を Pass に読み替えない。

### REQ-Rf1118CloseoutReassessment03-03: close recommendation の作成

`recommend close` または `recommend keep-open` を明確にし、条件ごとの根拠を示す。close を推薦する場合でも、Issue close は Coordinator が行う。keep-open を推薦する場合は blocking row を最小単位で残す。

## 非対象

- production code、driver、tools、workflow、consumer repository の変更
- 新規 EXT-L3、upstream driver build、workflow dispatch、Consumer 実行
- Issue close、受入条件の削除・緩和
- docs index の編集・再生成
- 既存 evidence の上書き

## 用語と判定基準

- `Pass`: 要求した lane/case が実行され、成功した。
- `Fail`: 要求した lane/case が実行され、失敗または verdict mismatch になった。
- `NotRun`: 実行手段や条件はあるが未実行である。Required scope の NotRun は受入未達として扱う。
- `Unsupported`: 対象環境や公開契約が lane/case を支持しない。根拠と影響範囲が必要であり、製品 capability の Pass ではない。
- `Deferred`: 別 Issue または後続 phase へ明示的に移す。
- `NotApplicable`: 対象外または存在しない lane/case である。

closeout 上の accepted disposition は capability verdict とは別である。formal Unsupported が accepted disposition でも、その laneを Pass と書かない。

## 受入条件

1. `evidence/rf1118/closeout-reassessment-3.md` に 8 条件の final audit matrix、B-row disposition、SHA chain、rf#1186/rf#1191/consumer-verify transcription、close recommendation、残リスクが記録されている。
2. 各 verdict に根拠リンク、run ID、artifact ID、SHA のうち該当するものが示されている。
3. positive overflow injection と open-stream typed invalidation が Pass に繰り上げられていない。
4. manual clean reopen が既存 stream の自動復旧や透過的 recovery に読み替えられていない。
5. merge commit exact-SHA CI の NotRun が residual interpretation として明示され、ゼロ件を success に読み替えていない。
6. docs chain は spec/design/test-spec/impl-ir/impl-exp の 5 ファイルで、この slice の判断と検証方法を追跡できる。

## 未解決のリスク

- 自然な shared-mode capture overrun が OS から surface するかは未検証である。
- 物理 USB removal や root-enumerated ではない virtual bus の asynchronous disappearance は rf#1191 の Unsupported 範囲外である。
- AudioLens/Synvelis の GUI real window、native dock、macOS、consumer-side headless lane は Consumer/別 OS gate として残る。
- merge commit `543dced7` exact-SHA CI は Daily CI へ委譲される residual NotRun である。
