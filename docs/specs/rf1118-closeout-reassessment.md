---
id: "SPEC-Rf1118CloseoutReassessment01"
type: "spec"
status: "proposed"
title: "rf#1118 closeout evidence reassessment"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  implements:
    - "https://github.com/scarecrow173/ruviform/issues/1118"
  verified-by:
    - "docs/test-specs/rf1118-closeout-reassessment.md"
  references:
    - "docs/specs/rf1118-closeout-evaluation.md"
    - "docs/specs/rf1118-input-live-attribution.md"
    - "docs/specs/rf1118-upstream-sysvad-comparison.md"
    - "evidence/rf1118/closeout-reassessment.md"
    - "POLICIES.md"
metadata:
  issue: 1118
---

# rf#1118 closeout evidence reassessment

## 位置づけとスコープ

本書は Issue `scarecrow173/ruviform#1118` の closeout 判定材料を再評価する docs/evidence-only slice の仕様である。PR #1145 の初回 closeout evaluation 後に merge された input path 修正群と upstream SysVAD comparison lane repair、および provisioned run `47139955001` を現行 main `9a96500573b49cb1e300b0be3cf71ccf3f505094` に照合する。

本 slice は production 修正ではない。production code、driver、CPAL/vendor、workflow、consumer repository、docs index、Issue close は変更しない。追加 EXT-L3 run、upstream driver build、consumer test も実行しない。

## 評価対象

1. Issue #1118 の 8 個の受入条件を、現行 main、merge 済み PR、evidence、workflow run artifact に照合する。
2. PR #1145 時点の blocking item だった upstream comparison、input path、3OS/consumer、xrun/device-loss の解消状況を分類する。
3. upstream SysVAD comparison の artifact acquisition Pass と、製品 regression 不存在証明または原因証明を分離する。
4. strict close の可否と、残る blocking rows を最小単位で整理する。close 可能な要素と外部 gate を混ぜない。
5. 既存 evidence を上書きせず、再評価結果を `evidence/rf1118/closeout-reassessment.md` に新規記録する。

## 要求

- 受入条件を削除・緩和しない。複合受入条件の一部だけが満たされた場合でも、正式 verdict を `Partial` にしない。
- verdict は `Pass` / `NotRun` / `Deferred` / `Unsupported` を使い、要求状態と実行結果を分ける。
- upstream comparison artifact の `Pass` は bounded artifact 取得の意味に限定する。regression 不存在、driver defect、adapter defect、原因証明へ読み替えない。
- upstream comparison run `47139955001` が post-fix adapter を対象にしていることを明示し、pre-fix の driver-vs-adapter causal experiment として扱わない。
- input path では deterministic attribution、production fix、live attribution、残る provenance 契約を分ける。
- 3OS/consumer evidence では、SHA `f9985c4c` で取得済みの証拠と、close 対象 HEAD `9a965005` に対する target-SHA evidence の有無を分ける。
- xrun/device-loss では、fault case の `Unsupported` と rf#1009 positive oracle の失敗を製品 regression と混同しない。
- close 判定材料を残しても Issue close は行わない。

## 非目標

- production code、driver、CPAL/vendor、workflow、consumer repository の変更
- 追加 EXT-L3 run、upstream SysVAD build、consumer repository test
- docs index（`docs/**/README.md`）の編集・再生成
- 既存 evidence の改ざん的な再解釈、失敗・欠測の正常化
- Issue close

## 受入条件（この slice）

- [ ] Issue #1118 受入条件ごとの最新 evidence 照合表が `evidence/rf1118/closeout-reassessment.md` に残る。
- [ ] upstream comparison、input path、3OS/consumer、xrun/device-loss の解消/未解消が分類される。
- [ ] close 可否、残り blocking rows、外部 gate owner が根拠付きで記録される。
