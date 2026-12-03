---
id: "TSPEC-Rf1118CloseoutReassessment01"
type: "test-spec"
status: "proposed"
title: "rf#1118 closeout evidence reassessment テスト仕様"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-closeout-reassessment.md"
  references:
    - "evidence/rf1118/closeout-reassessment.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout evidence reassessment テスト仕様

## 目的

本 slice が production 変更なしに evidence reassessment だけを行ったこと、受入条件 verdict を POLICIES.md の語彙で正直に記録したことを検証する。コード検証ではなく、Markdown/front matter/リンク/変更範囲の軽量確認を正規検証とする。

## Rules

- Rule: Issue #1118 の 8 個の受入条件をすべて照合表に残す。いずれも削除・緩和しない。
- Rule: verdict は `Pass` / `NotRun` / `Deferred` / `Unsupported` を使い、`Partial` を正式 verdict にしない。
- Rule: upstream comparison の artifact acquisition Pass と製品受入 Pass を分ける。post-fix run であること、CPAL-only であること、Native upstream leg 不在を明示する。
- Rule: input path の deterministic attribution、production fix、live attribution、provenance Deferred を分ける。
- Rule: `f9985c4c` で取得済みの 3OS/consumer evidence と、`9a965005` に対する target-SHA evidence NotRun を分ける。
- Rule: xrun/device-loss の Unsupported と rf#1009 positive oracle failure を製品 regression と混同しない。
- Rule: production code、driver、CPAL/vendor、workflow、consumer repository、docs index に差分を作らない。
- Rule: close 判定材料を残しても Issue close は行わない。

## Pass 規則

1. `evidence/rf1118/closeout-reassessment.md` に全受入条件の照合表がある。
2. upstream comparison の bounded artifact 取得結果、解釈 guard、Native leg 不在が併記されている。
3. input path、3OS/consumer、xrun/device-loss の解消/未解消が分類されている。
4. strict close 可否、blocking rows、外部 gate owner が明示されている。
5. `git diff --name-only` が許可された docs/evidence 範囲に留まる。
6. Markdown/front matter/リンクの軽量確認が Pass する。実行していない検証を Pass と書かない。

## Fail 規則

- 受入条件を削除・緩和する、または `Partial` を正式 verdict として使う。
- upstream comparison artifact acquisition Pass を regression 不存在証明や原因証明に読み替える。
- Native upstream leg がないのに受入条件 3 を Pass にする。
- input path の残る provenance Deferred を消す。
- consumer の独立受入や target-SHA CI を実行していないのに Pass と偽る。
- docs index を編集・再生成する。

## NotRun / Deferred / Unsupported

- 追加 EXT-L3、upstream SysVAD build、consumer repo test: 本 slice では NotRun。
- input capture provenance 再分類: Deferred。
- xrun/device-loss fault 観測: 現行 artifact に従い Unsupported。
- close 対象 HEAD `9a965005` の Full CI/consumer tuple: NotRun。
