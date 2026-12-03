---
id: "EVIDENCE-Rf1034FinalCiConfirmation01"
type: "evidence"
status: "proposed"
title: "rf#1034 final CI confirmation"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1034"
  references:
    - "evidence/rf1034/closeout-reassessment.md"
metadata:
  issue: 1034
  evaluation-kind: final-ci-confirmation
---

# rf#1034 final CI confirmation

## 対象

close 対象の main SHA は `39671e876d26077631a293d8d4e274c0ae978c3f` である。`evidence/rf1034/closeout-reassessment.md` で残った AC6 は、この SHA に対する canonical CI evidence の取得だった。

## 実行結果

workflow `ci` を `expected_sha=39671e876d26077631a293d8d4e274c0ae978c3f` で手動実行した。run id は `47195351530`、run URL は https://github.com/scarecrow173/ruviform/actions/runs/47195351530 である。

初回 attempt では `ui-verify-macos` が step 開始前に cancelled になり、`ci-summary` は fail-closed 判定で failure になった。この cancelled は製品検証の失敗ではなく、runner 割当前の infrastructure 中断として扱う。failed job だけを rerun した attempt 2 では `ui-verify-macos` が success、`ci-summary` が success になり、run 全体の conclusion は success になった。最終的に failure・cancelled の job は残っていない。

主な artifact は次のとおりである。

| artifact | id | 意味 |
| --- | ---: | --- |
| `ci-summary-report-attempt-2` | `15773050266` | attempt 2 の fail-closed 集計結果 |
| `checkout-sha-ui-verify-macos-attempt-2` | `15772140245` | 再実行した macOS UI lane の checkout SHA evidence |
| `checkout-sha-verify-ubuntu-latest-attempt-1` | `15768903132` | Ubuntu 基本 lane の checkout SHA evidence |
| `checkout-sha-verify-windows-latest-attempt-1` | `15769626733` | Windows 基本 lane の checkout SHA evidence |

`ci` workflow は `expected_sha` と実際の checkout SHA が一致しなければ `ci-summary` を fail にする。attempt 2 の `ci-summary` success は、この run が対象 SHA `39671e876d26077631a293d8d4e274c0ae978c3f` を検証したことの確認を含む。

## verdict

AC6「`mise run` の対象 lane が passする」は **Pass** とする。根拠は、対象 SHA に対する canonical `ci` run の全 lane success と、`ci-summary` による checkout SHA 一致確認である。

`evidence/rf1034/closeout-reassessment.md` の AC1〜AC5 はすでに Pass と評価されている。したがって、Issue #1034 の strict close を妨げる blocking row は残っていない。

## 範囲外

この evidence は canonical CI の確認だけを記録する。追加の provisioned baseline rerun、Synvelis consumer round-trip、rf#1118 の broader closeout、input capture provenance、PortCls position source attribution は扱わない。
