---
id: "DESIGN-Rf1132DeliveryBudget01"
type: "design"
status: "proposed"
title: "rf#1132 L1 delivery budget oracle 設計"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1132"
  implements:
    - "docs/specs/rf1132-l1-delivery-budget.md"
  verified-by:
    - "docs/test-specs/rf1132-l1-delivery-budget.md"
metadata:
  issue: 1132
---

# rf#1132 L1 delivery budget oracle 設計

## 責務境界

判定 oracle は production host ではなく test harness に置く。production host は既存どおり `EndpointProcessOutcome` と provenance を返し、bridge は既存どおり `ProcessOutcomeReport` を emit する。本 slice はそれらの意味を変えず、consumer/test 側で window・budget・attribution を評価する。

この境界により、RT callback に allocation、blocking、retry、ledger を追加しない。lookahead correction も consumer 側の解釈であり、RT leg の sequence 操作ではない。

## oracle の内部表現

host-side integration test は次の test-local 型を持つ。

- `DeliveryBudget`: warmup、lookahead、measurement window、allowed deficit。
- `BudgetObservation`: `Delivered`、`Deficit(SubmitDropped/Missing/Rejected/Mismatch)`、`Warmup`、`Unsupported`。
- `DeliveryTally`: opportunity 数、delivered、原因別 deficit、unsupported。
- `DeliveryAssessment`: `Pass/Fail/NotRun/Unsupported`、attribution、tally。

public API ではないため enum は crate 外 contract ではない。public provenance enum からの mapping だけを test が持ち、rf#1129 の語彙を authority とする。`LatencyWarmup` は deficit ではなく warmup として扱う。mapping できない将来 variant は `_` で `Unsupported` に落とし、Pass にしない。

## fixture 設計

positive fixture では serial control round-trip を 2 回行う既存 pipeline barrier を使う。これは child を production のように pacing するのではなく、test 内で doorbell completion を result channel へ確定的に観測する ordering primitive である。

negative fixture は `--hang-after-msgs=5` を使う。`Scan/CreateInstance/Initialize/Activate/StartProcessing` は成功し、その後の `BlockIn` は読まれるが返答されない。最初の 3 submit は slot を占有し、以降は `SubmitDropped` になる。一方で初期 submit は `Missing` となるため、`SubmitDropped` の多さではなく `Missing` の budget 超過が starvation attribution を駆動することを確認する。

`--block-service-ms=N` は `l1-test-worker` の test-only knob である。child が shared-memory slot を読む前に controlled service time を入れ、負荷 fixture が scheduler 任せの wall-clock race だけに依存しないようにする。host RT callback 側へ sleep/blocking は追加しない。

## lookahead correction

固定 512 frames、lookahead 2 の本 oracle では、物理 call ordinal を固定長で割って source call を引く。`ProcessOutcomeReport.start` 自体は物理位置なので、evidence でも physical position と corrected source position を区別して表記する。

可変長 engine では除算で復元できない。したがって fixed-frame oracle だけを実装し、alignment しない position は `None`/Unsupported とする。将来 bridge consumer が可変長 engine を扱う場合は、engine 側 call-index ledger を先に定義する必要がある。

## rf#1125 origin case の移行方針

`real_test_plugin_l1_instrument_note_lifecycle` では、従来の `delivered >= 4` を budget 語彙へ置き換える。window は 12 physical calls のうち warmup 2 calls を除いた `2..12`、opportunities は 10、allowed deficit は 6 とする。したがって delivered 4 は allowed deficit 6 と同じ bound を持つが、判定文脈は「4 個あればよい」ではなく「10 opportunities のうち deficit 6 まで」になる。

real ABI lane は high-level host counter を使うため、`passthrough_submits == 0` を matched/delivered、`passthrough_submits > 0 かつ dropped_submits > 0` を `SubmitDropped`、`passthrough_submits > 0 かつ dropped_submits == 0` を `Missing` の観測近似として扱う。これは rf#1129 provenance を置き換えるものではなく、既存 lane が持つ観測範囲内の移行である。

## 却下した設計

- host public API へ budget evaluator を追加する案: consumer policy を production crate へ固定し、RT/non-RT 境界を曖昧にするため却下。
- negative fixture を wall-clock timeout のみで判定する案: CI load に依存し、backpressure と starvation の因果を分けられないため却下。
- `SubmitDropped` を starvation とみなす案: この欠損は child へ到達する前の bounded flow control であり、starvation の語義を壊すため却下。
- substituted block を deterministic content oracle に含める案: replay は defined output だが fresh child work ではないため却下。
