---
id: "TSPEC-Rf1034CloseoutReassessment01"
type: "test-spec"
status: "proposed"
title: "rf#1034 closeout evidence reassessment テスト仕様"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1034-closeout-reassessment.md"
  references:
    - "evidence/rf1034/closeout-reassessment.md"
    - "POLICIES.md"
metadata:
  issue: 1034
---

# rf#1034 closeout evidence reassessment テスト仕様

## 目的

本 slice が production 変更なしに evidence reassessment だけを行ったこと、受入条件 verdict を POLICIES.md の語彙で正直に記録したことを検証する。コード検証ではなく、Markdown/front matter/リンク/変更範囲の軽量確認を正規検証とする。

## Rules

- Rule: Issue #1034 の 6 個の受入条件をすべて照合表に残す。いずれも削除・緩和しない。
- Rule: verdict は `Pass` / `NotRun` / `Deferred` / `Unsupported` を使い、`Partial` を正式 verdict にしない。
- Rule: rf#1118 の修正効果を根拠なしに転用しない。rf1034 baseline case の post-fix artifact を直接照合する。
- Rule: direct attribution と旧 event の pattern correlation を分ける。
- Rule: Synvelis consumer round-trip の Pass/Fail を upstream evidence に転用しない。
- Rule: close 対象 SHA の canonical lane evidence を実行していないのに Pass と書かない。
- Rule: production code、driver、CPAL/vendor、workflow、consumer repository、docs index に差分を作らない。
- Rule: close 判定材料を残しても Issue close は行わない。

## Pass 規則

1. `evidence/rf1034/closeout-reassessment.md` に全受入条件の照合表がある。
2. baseline observation、WMI/driver attribution、rf1118 fix evidence、post-fix provisioned artifact の run id、SHA、artifact、result が記録されている。
3. strict close 可否、blocking rows、外部 gate owner、次 slice 候補が明示されている。
4. `git diff --name-only` が許可された docs/evidence 範囲に留まる。
5. Markdown/front matter/リンクの軽量確認が Pass する。実行していない検証を Pass と書かない。

## Fail 規則

- 受入条件を削除・緩和する、または `Partial` を正式 verdict として使う。
- workflow conclusion success を case-level Pass に読み替える。
- 旧 event の pattern correlation を direct proof と偽る。
- consumer の Pass/Fail を upstream verdict に転用する。
- close 対象 SHA の検証を実行していないのに AC6 を Pass にする。
- docs index を編集・再生成する。

## NotRun / Deferred / Unsupported

- 追加 provisioned run、driver build、consumer repo test: 本 slice では NotRun。
- close 対象 SHA `15a2d0ca` の canonical CI/mise lane: NotRun。
- input capture provenance 再分類: Deferred。
- PortCls position source attribution: Deferred。
