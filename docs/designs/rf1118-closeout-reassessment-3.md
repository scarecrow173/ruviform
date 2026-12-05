---
id: "DESIGN-Rf1118CloseoutReassessment03"
type: "design"
status: "proposed"
title: "rf#1118 closeout 再評価 3 設計"
created: "2026-12-05"
updated: "2026-12-05"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1118-closeout-reassessment-3.md"
  references:
    - "evidence/rf1118/closeout-reassessment-2.md"
    - "evidence/rf1118/closeout-reassessment-3.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout 再評価 3 設計

## 設計の目的

evidence chain の結論を、Issue #1118 の close recommendation へ一貫して接続する。設計対象は監査手順と判定ルールであり、production implementation ではない。

この設計では、三つの混同を防ぐ。第一に、workflow run success と lane/case verdict を分ける。第二に、formal Unsupported の accepted disposition と製品 capability Pass を分ける。第三に、pin revision lineage の production behavior evidence と merge commit exact-SHA CI の欠測を分ける。

## 全体構成

```text
Issue #1118 acceptance conditions
    │
    ├─ prior rf1118 evidence chain（reassessment-2 まで）
    ├─ rf#1186 positive xrun injection evidence
    ├─ rf#1191 device-loss invalidation/recovery evidence
    ├─ consumer-verify tuple/lane artifacts
    └─ close target SHA chain（git + Actions API）
         │
         ▼
machine-readable artifact audit JSON
         │
         ▼
final audit matrix / B-row disposition / close recommendation
```

監査 JSON は一次資料の抜粋と照合結果であり、判断そのものではない。最終判断は人間が読める evidence Markdown に記録し、JSON は再確認用の索引として使う。

## 判定設計

### DES-Rf1118CloseoutReassessment03-01: lane verdict を優先する

workflow run conclusion は artifact 取得の成立を示すだけであり、各 lane/case の製品判定ではない。consumer-verify、EXT-L3、ci-summary について、run success を確認した後、artifact 内の tuple、lane、case JSON を読む。

この設計により、artifact download が成功しても `gui-real-window` の Unsupported を消したり、`positive-overflow-drop-input` の formal Unsupported を Pass にしたりしない。

### DES-Rf1118CloseoutReassessment03-02: capability と closeout disposition を分離する

positive overflow injection と open-stream typed invalidation は capability verdict として Unsupported のまま残す。closeout 判定では、根拠、境界、代替 lane、残リスクが evidence 化されているかを別途評価する。

`Unsupported` を accepted disposition として扱えるのは、POLICIES が Unsupported を根拠を伴う技術的非対応として定義し、Required の NotRun/Fail とは区別しているからである。ただし、この accepted disposition は製品利用者へ capability があると見せる根拠にはしない。

### DES-Rf1118CloseoutReassessment03-03: close target SHA chain を二段で扱う

第一段は Consumer pin revision `8ed7cd7d` の exact-SHA evidence である。ci run 47470270457 と daily-ci run 47470243703 の success、ci-summary の checkout SHA 一致、consumer tuple shaMatch true を確認する。

第二段は merge commit `543dced7` への chain である。`8ed7cd7d` が ancestor であること、`crates/` diff がゼロであること、non-`crates/` diff の分類を確認する。`543dced7` exact-SHA CI がゼロ件なら NotRun のまま残し、zero-diff chain の成立を Pass の代替にしない。

## 代替案

### 追加 EXT-L3 を実行する

却下する。この slice は evidence/bookkeeping であり、新規 workflow dispatch と追加 EXT-L3 は非目標である。rf#1186/rf#1191 は既に fresh EXT-L3 evidence を持つ。

### merge commit exact-SHA CI がないため keep-open とする

今回は採用しない。`crates/` diff がゼロであり、production Rust behavior evidence を pin revision lineage で追跡できる。ただし、exact-SHA CI の欠測は消さず、Daily-CI tracked residual NotRun として残す。zero-diff chain が成立しなければ blocking とする。

### formal Unsupported を close blocker のまま残す

今回は採用しない。rf#1186/rf#1191 は formal Unsupported の理由、第一境界、代替 lane、残リスクを evidence 化して close 済みである。Unsupported を Pass にしない一方で、同じ Unsupported を根拠なく無期限 blocker にすると、POLICIES の verdict 区別を使えない。

## エラー処理と整合性

監査中に artifact が欠ける、SHA が一致しない、`crates/` diff が残る、ancestor 関係が成立しない場合は、推測で補わず blocking として報告する。今回の照合ではこれらの blocking 条件は成立しなかった。

既存 evidence を上書きせず、新規 `closeout-reassessment-3` 系ファイルだけを追加する。docs index は Coordinator が統合時に整備するため、この設計では index 同期を検証対象に含めない。

## 整合性ルール

- verdict は Pass/Fail/NotRun/Unsupported/Deferred/NotApplicable を区別する。
- run ID、artifact ID、SHA は可能な限り個別に記録する。
- manual clean reopen は bounded manual recovery capability であり、automatic transparent recovery ではない。
- Consumer 固有 lane は rf#1118 の共通 timestamp 修正受入へ転用しない。
- 実行していない検証を Pass と書かない。
