---
id: "SPEC-Rf1118CloseoutEvaluation01"
type: "spec"
status: "proposed"
title: "rf#1118 closeout evidence evaluation"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-closeout-evaluation.md"
  references:
    - "docs/specs/rf1118-output-callback-timestamp-fix.md"
    - "docs/specs/rf1118-adapter-chunk-attribution.md"
    - "docs/specs/chunk-timestamp-synthesis.md"
    - "evidence/rf1118/closeout-evaluation.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout evidence evaluation

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の closeout 判定材料を整理する evidence evaluation slice の仕様である。production 修正、追加 EXT-L3 実行、upstream SysVAD build、consumer repository 変更、Issue close は行わない。

対象は次の 5 問である。

1. Issue #1118 の全受入条件に対し、現行 evidence を `Pass` / `NotRun` / `Deferred` / `Unsupported` で照合すること。
2. upstream SysVAD 比較が原因帰属に必要かを、adapter attribution 確定後の証拠構造から評価すること。
3. input path に同型の chunk timestamp 問題があるかを、コード構造と既存 measured evidence に分けて評価すること。
4. AudioLens / Synvelis への consumer 影響を、修正後の公開 semantics（`callback` = backend invocation instant、`playback` = media timing）から評価すること。
5. Issue を strict に close できるかどうかの判定材料を残すこと。

## 要求

- 受入条件を削除・緩和しない。不足は `NotRun`、`Deferred`、または `Unsupported` として残す。
- 事実・推論・未確定性を分ける。artifact の series 取得成功を原因証明と混同しない。
- upstream SysVAD 比較について、不要と判断する場合はその論拠と残る不確実性を示す。必要と判断する場合は最小 bounded comparison plan を示す。
- input path では、構造上の同型性と measured evidence の有無を分ける。measured evidence がない範囲を `NotRun` とする。
- consumer 影響では、直ちに必要な移行の有無と、独立 consumer 受入 evidence の有無を分ける。
- close 可能と判断する場合でも Issue close は Coordinator が行う。本 slice では close しない。

## 非目標

- production code、driver、CPAL/vendor、consumer repository の変更
- upstream SysVAD build または追加 EXT-L3 run
- docs index（`docs/**/README.md`）の編集・再生成
- `evidence` の改ざん的な再解釈、失敗・欠測の正常化

## 受入条件（この slice）

- [ ] Issue #1118 の受入条件ごとの evidence 照合表が `evidence/rf1118/closeout-evaluation.md` に残る。
- [ ] upstream SysVAD 比較の必要性/不要性が根拠付きで分類される。
- [ ] input path と consumer 影響の残件が `Pass` / `NotRun` / `Deferred` / `Unsupported` で区別される。
