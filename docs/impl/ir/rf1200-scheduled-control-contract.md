---
id: "IMPLIR-Rf1200ScheduledControl01"
type: "impl-ir"
status: "proposed"
title: "rf#1200 scheduled control contract 実装記録"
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

# rf#1200 scheduled control contract 実装記録

## 実装範囲

- `crates/ruviform-media-core/src/transport_schedule.rs`
- `crates/ruviform-media-core/src/lib.rs`
- `crates/ruviform-audio-plugin-bridge/src/control.rs`
- `crates/ruviform-audio-plugin-bridge/src/node.rs`
- `crates/ruviform-audio-plugin-bridge/src/dispatch.rs`
- `crates/ruviform-audio-plugin-bridge/src/lib.rs`
- `crates/ruviform-audio-plugin-bridge/tests/scheduled_control.rs`
- `docs/specs/rf1200-scheduled-control-contract.md`
- `docs/designs/rf1200-scheduled-control-contract.md`
- `docs/test-specs/rf1200-scheduled-control-contract.md`

## core 実装

`TransportScheduler` に `request_scheduled`、`install_plan_scheduled`、`stage_scheduled_group` を追加した。scheduled entry は absolute `EngineFrame` を保持し、callback-relative `due_frames` へ変換しない。`ScheduleCorrelationToken` は caller が採番する非零 value で、`AppliedReceipt::correlation` に `Some(token)` として echo される。legacy entry は `None` のままである。0 は receipt の bounded `Option` 表現を保つために reserved とした。

pending entry は `fail_closed_late` を持つ。legacy entry は従来どおり past due を callback start で apply する。scheduled entry は `due < callback_start` で apply せず `RejectReason::ApplyInPast` の rejected receipt を出す。`due == callback_start` は late ではない。epoch mismatch は scheduled path で `InvalidEpoch`、legacy path では従来の `StaleGeneration` に分けた。device restart 後の stale scheduled pending も `InvalidEpoch` で reject し、旧 epoch の frame 数値を新 epoch として apply しない。receiptの `requested_frame` は旧 epochの元の request frameを保持し、`clock_epoch` だけが restart後epochを示す。

`stage_scheduled_group` は validate-all-then-commit である。pending budget を group 全体で先に確保し、epochと command validation を全 item に行ってから pending へ挿入する。失敗時は pending と成功側 receipt を作らず、item index・typed reason・correlation tokenを持つ `ScheduledApplyRejection` を返す。same-due insertion は既存の stable FIFO を使う。

`AppliedReceipt` と `ScheduleFault` に correlation field を追加した。apply boundaryの `UnrepresentableBoundary` faultがちょうど1件の pending itemに帰属する場合はその tokenを echoする。複数 item共有、loop/event/budget、wrong-epoch startなど単一 itemに帰属しない faultでは `None` を保持し、tokenを捏造しない。receiptは RT path で Copy/bounded のままにする必要があるため、Box化はせず、サイズに関する clippy 指摘には理由付き `expect` を付けた。

## bridge 実装

`ScheduledControlItem` は transport command、plan install、stamped plan installを表し、absolute `apply_at` と caller tokenを持つ。`ScheduledControlGroup` は 64 item 上限の fixed inline storageである。`Vec`/`Box` を使わず、RT pop で heap free が発生しない形にした。この意図的な enum size tradeoff は design doc に記録し、clippy の `large_enum_variant` には理由付き `expect` を付けた。

`PluginNodeControl::schedule_control_group` は non-RT enqueue boundaryで empty、frame base、bounded plan retention、control queue capacityを検査する。失敗時は queue・retention・vault・stamp・schedulerを変更しない。enqueue成功時だけ monotonic group sequenceを進める。

RT node は `ScheduledGroup` を 1 control message として drain する。`CTRL_DRAIN_MAX` は message数 capであり、group内 item数 capではない。RT validation は epoch、late、frame base、vault容量、capability invalidation、stamp conflict、stamp table容量を group全体について行い、その後 core atomic stagingを呼ぶ。core stagingが成功した場合だけ vaultと stamp tableへ commitする。失敗時は全 itemについて enqueue 順の `ScheduledControlRejected` reportを出し、root-cause itemだけ実原因、siblingsは `GroupAborted` を持つ。

plan `Arc` は non-RT bounded retentionが group sequence単位で保持する。`ScheduledControlAccepted` または最初の `ScheduledControlRejected` を drain側で観測した時点で groupの retention entryを解放する。これにより rejected groupの dropが RTで最後の `Arc` dropにならない。accepted groupは vaultが参照を持つ。report lossがあると retention entryが残り得るが、これは bounded backpressureであり成功として扱わない。

`dispatch.rs` は scheduled group reportを parameter dispatch attributionへ影響させない no-op armとして扱う。parameter event attribution は従来の receipt/fault/stale/vault報告の意味を維持する。

## テスト

core に次を追加した。

- absolute frame/token echo
- past applyの fail-closed late rejectionと transport state/live plan/event delivery非変化
- exact future frameと same-frame FIFO
- epoch mismatchの atomic staging
- device restart後の stale epoch rejectionと `requested_frame` の旧epoch frame identity
- legacy past pending compatibility
- `rt_scheduled_group_stage_and_apply_no_alloc`

bridge `tests/scheduled_control.rs` に次を追加した。

- mixed command/install/stamped install groupの同一callback FIFO drain
- 33 item groupが `CTRL_DRAIN_MAX` を超えても分割されないこと
- apply-in-past group rejectionと token echo
- control queue `Full`/`TooLarge`/`FrameBaseMismatch`/`VaultExceeded`/`CapabilityStale` の table-driven failure rows
- scheduler pending `Full`、stamp conflict、RT-stage `VaultExceeded`/`CapabilityStale` の terminal reportと partial vault/stamp/apply無し
- fail-closed lateでの playing transport/live plan identity/event delivery非変化
- legacy compatibilityと fault token echo regression
- accepted/rejected mixed sequenceの caller token correlation
- `rt_scheduled_group_drain_stage_apply_report_no_alloc`

## 変更しなかった範囲

既存 callback-relative API、`target.rs` の caller migration、docs index、CI lane、外部依存、consumer repository、Issue操作は変更していない。lease外の `vault.rs`、`status.rs`、`attach.rs`、`factory.rs`、`input.rs` も変更していない。

## 残余

- macOS/Linux OS-L1 と merge後の統合 CI はローカル Windows結果で Passにしない。Coordinatorが対象SHAのCI証拠で確認する。
- docs index は Coordinatorが統合時に整備する。
- 形式的検証の新規 proof target は追加していない。
