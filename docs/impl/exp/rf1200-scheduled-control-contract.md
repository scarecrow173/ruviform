---
id: "IMPLEXP-Rf1200ScheduledControl01"
type: "impl-exp"
status: "proposed"
title: "rf#1200 scheduled control contract 実験記録"
created: "2026-12-05"
updated: "2026-12-06"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1200-scheduled-control-contract.md"
    - "docs/designs/rf1200-scheduled-control-contract.md"
  verifies:
    - "docs/test-specs/rf1200-scheduled-control-contract.md"
metadata:
  issue: 1200
---

# rf#1200 scheduled control contract 実験記録

## 実験環境

- OS: Windows 11 / x86_64
- 実行環境: Orca worktree `G:/orca/workspaces/ruviform/rf1200-control-contract`
- verification entrypoint: mise task
- 対象 base: `543dced72218c93df510896a618024fe4eb80748`

## 設計・実装で効いたこと

absolute frameを envelope から scheduler pending までそのまま持たせたことで、enqueue と callback drain の間に cursor が進んでも consumer intent が変わらないことを直接 test できた。callback-relative `due_frames` を scheduled path の内部表現に使わなかったため、late判定を bridge drain時刻と core callback start時刻の両方で fail-closed に整理できた。

groupを fixed inline storage にしたことで、RT popでの heap free を構造的に排除できた。一方で `NodeControl` enum size は大きくなる。clippy が提案する Box化は RT free を再導入するため採用できず、size tradeoff は design doc と理由付き `expect` に残す形が有効だった。

atomicityは validate-all-then-commit に限定すると実装が追いやすかった。bridgeは vault/stamp commit前に core staging結果を待ち、coreは pending budgetを group全体で先に確保する。失敗時の rollback を書かずに済む代わりに、validationが commit可能な容量だけを通す必要がある。vault/stampは同一 RT threadだけが変更するため、この順序で partial commitを防げた。

plan `Arc` の寿命は group atomicity より別問題だった。rejected groupを RTで dropしても最後の参照にならないよう、non-RT retentionを enqueue時に必ず確保する必要があった。retention releaseを report観測に結び付けたことで、RT noalloc契約と bounded backpressureを両立できた。

receiptへの token追加は `Option<ScheduleCorrelationToken>` の layoutに影響した。Box化は RT contractに反するため、token raw value 0を reservedにして niche optimizationを使える型にした。caller tokenの自由度は非零 `u64` に制限されるが、receiptを Copy/bounded に保つ判断としては十分だった。

## 検証で効いたこと

- exact frame testを callback boundaryまたぎで書いたことで、「callback終端を含まない half-open」 semanticsと absolute frame保存を分けて確認できた。
- 33 item group testでは scheduler pending budgetが default 16のままだと `Full` で rejectされることが分かった。test fixtureはこの AC専用に `max_pending_applies=80` を使い、drain cap非分割と pending budget failureを混同しないようにした。
- bridge RT testは空 planを使い、plugin recording fixture側も固定長配列と reserve済み outer Vecにした。これにより measurement window内の allocationが test fixture由来か production path由来かを分けられた。

## 残りの注意点

- `AppliedReceipt` / `ScheduleFault` に fieldを追加している。repository内 callerは更新済みだが、外部 pre-1.0 consumerが struct literalで構築している場合は source compatibility に影響し得る。本sliceでは receipt correlationを contract requirementどおり表現するためこの additive fieldを採用し、既存 runtime semanticは変えていない。
- correlation token 0 は reserved。consumerは非零 tokenを採番する必要がある。
- report channel lossがあると retention解放が遅れ、最終的に `Full` backpressureになる。成功扱いしない設計だが、consumerは `drain_reports_with_loss` と overflow counterを観測する必要がある。
- group sizeは64でも、scheduler pending budgetが小さい nodeでは acceptedではなく typed `Full` rejectionになり得る。これは drain cap非分割とは独立した bounded capacity contractである。round-1では future pendingを80件埋めてから64 item groupを入れ、scheduler staging由来の `Full` を直接観測した。
- vault容量と stamp table容量が同じで、stamped installも必ず vault slotを使う現行 invariant では、scheduled group validationの `ParamStampOverflow` は `VaultExceeded` に先行されて到達しない。test-specは unreachable rowを成功扱いせず、この語を legacy stamped install pathに限定した。
- fault correlationは全faultへ一律tokenを付ける設計では意味を壊す。apply boundaryに単一 pending itemがある `UnrepresentableBoundary` のみ tokenを echoし、共有/non-attributable faultは `None` にする attribution ruleが必要だった。
- 3OS OS-L1と merge後の統合検証はローカル結果で代替しない。Coordinatorが対象SHAのCI証拠で確認する。
