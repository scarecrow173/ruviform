---
id: "TSPEC-Rf1118CloseoutEvaluation01"
type: "test-spec"
status: "proposed"
title: "rf#1118 closeout evidence evaluation テスト仕様"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/specs/rf1118-closeout-evaluation.md"
  references:
    - "evidence/rf1118/closeout-evaluation.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout evidence evaluation テスト仕様

## 目的

本 slice が production 変更なしに evidence evaluation だけを行ったこと、受入条件の verdict を POLICIES.md の語彙で正直に記録したことを検証する。コード検証ではなく、文書・構成の軽量確認を正規検証とする。

## Rules

- Rule: Issue #1118 の 8 個の受入条件をすべて照合表に残す。いずれも削除・緩和しない。
- Rule: verdict は `Pass` / `NotRun` / `Deferred` / `Unsupported` を使い、要求状態と分ける。`Partial` を正式 verdict にしない。
- Rule: upstream SysVAD 比較、R05〜R07、input measured attribution、consumer independent evidence、docs index の扱いを個別に示す。
- Rule: workflow run / artifact / SHA / digest / regression count を、取得した evidence に基づいて記録する。job green だけを個別 case の Pass としない。
- Rule: production code、driver、CPAL/vendor、consumer repository、docs index に差分を作らない。
- Rule: close 判定材料を残しても Issue close は行わない。

## Pass 規則

1. `evidence/rf1118/closeout-evaluation.md` に全受入条件の照合表がある。
2. upstream SysVAD 比較の必要性評価に、原因帰属へ必要でない論拠と残る不確実性が併記されている。
3. input path の構造的問題、measured evidence 不在、production 変更 Deferred が区別されている。
4. AudioLens / Synvelis について直ちに必要な移行の有無と独立 evidence の未実施が区別されている。
5. strict close 可否と blocker が明示されている。
6. `git diff --name-only` が許可された docs/evidence 範囲に留まる。
7. `mise run fmt-check` が exit 0、または失敗理由が docs-only 変更と無関係であると証拠付きで記録される。

## Fail 規則

- 受入条件を削除・緩和する、または `Partial` を正式 verdict として使う。
- upstream SysVAD 非実施を Pass に読み替える。
- input path の measured evidence がないのに実害あり/なしを断定する。
- consumer repository を変更する、または consumer の独立受入を Pass と偽る。
- docs index を編集・再生成する。

## NotRun / Deferred / Unsupported

- 追加 EXT-L3、upstream SysVAD build、consumer repo test: 本 slice では NotRun。
- input production semantics 変更: Deferred。
- xrun/device-loss fault 観測は既存 artifact で Unsupported なら、そのまま Unsupported と記録する。
