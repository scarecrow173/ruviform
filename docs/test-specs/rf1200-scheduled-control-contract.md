---
id: "TESTSPEC-Rf1200ScheduledControl01"
type: "test-spec"
status: "proposed"
title: "rf#1200 scheduled control contract テスト仕様"
created: "2026-12-05"
updated: "2026-12-06"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1200"
  verifies:
    - "docs/specs/rf1200-scheduled-control-contract.md"
  implements:
    - "docs/designs/rf1200-scheduled-control-contract.md"
metadata:
  issue: 1200
---

# rf#1200 scheduled control contract テスト仕様

## 検証レベル

headless scheduling/control contract のため OS-L1 の範囲で検証する。GUI-L2 / EXT-L3 は、実 window、実 OS audio device、実 plugin ABI host pathを変更しない限り NotApplicable とする。ローカル検証は変更範囲の検証であり、3OS統合検証は merge 後の対象 SHA の CI 証拠で確認する。

## AC / test matrix

| AC | test | 観測する挙動 |
| --- | --- | --- |
| absolute due + token | `scheduled_group_public_contract_echoes_absolute_frame_and_token`（core integration） | `apply_at` が receiptの requested/applied frameに保たれ、tokenが echo される。enqueue後にcursorが進んでも指定frameが変わらない。 |
| fail-closed late | `scheduled_past_apply_at_is_rejected_without_apply`（core） | past `apply_at` が `ApplyInPast` であり、transport state/generation/live plan identity/delivered eventsが baselineから変わらない。 |
| bridge late report | `scheduled_group_apply_in_past_rejects_whole_group`（bridge） | typed report、token echo、vault/stamp/apply無し。playing transportと既存live planの event deliveryが継続する。 |
| exact future frame / FIFO | `scheduled_future_items_apply_exact_frame_in_fifo_order`（core） | future exact frame、same frame複数 itemの stable ordering/FIFO。 |
| epoch mismatch | `scheduled_group_epoch_mismatch_is_atomic_and_typed` / `scheduled_device_restart_rejects_stale_epoch_without_apply`（core）、`scheduled_mixed_sequence_correlates_by_caller_token`（bridge） | wrong epochが typed error/receipt/reportになり、別epoch frameとして applyされない。device restart後の stale scheduled itemも silent applyされず、receiptの `requested_frame` は旧epochの identityを保つ。 |
| mixed atomic group | `scheduled_mixed_group_drains_fifo_in_one_callback`（bridge） | command/install/stamped install mixed groupが同一callbackで caller enqueue順に drainされる。 |
| drain cap non-split | `scheduled_group_larger_than_ctrl_drain_max_commits_in_one_callback`（bridge） | `CTRL_DRAIN_MAX + 1` 以上の accepted groupが同一callbackで全item stagingされる。 |
| failure taxonomy | `scheduled_group_failures_have_no_partial_effects` / `scheduled_group_rt_failure_rows_have_no_partial_commit`（bridge table-driven） | control queue `Full`/`TooLarge`/`VaultExceeded`/`FrameBaseMismatch`/`CapabilityStale`、scheduler pending `Full`、stamp conflictで partial enqueue/vault/stamp/apply無し。全itemに terminal typed reportがある。 |
| token correlation | `scheduled_mixed_sequence_correlates_by_caller_token`（bridge）、`scheduled_single_item_boundary_fault_echoes_correlation_token`（core） | accepted/rejected mixed sequenceを scheduler-local `CommandId` 予測なしで ledger順に correlationできる。単一itemに帰属する boundary faultも tokenで correlationできる。 |
| RT NoAlloc/NoBlock | `rt_scheduled_group_drain_stage_apply_report_no_alloc`（bridge RT lane） | measurement window内に control pop/group validation/core staging/apply/receipt/report pushを含む。 |
| core RT scheduled path | `rt_scheduled_group_stage_and_apply_no_alloc`（core RT lane） | scheduled batch stageと exact apply/receipt productionが allocation-free。 |
| legacy compatibility | `legacy_past_pending_applies_at_callback_start`（core） / 既存 bridge tests | callback-relative legacy semanticが維持される。 |
| rustdoc contract | compile + rustdoc review | consumer責務、late rejectionの Exact evidence 扱い、bounded/NoAllocが public rustdocに書かれる。 |

test名は実装時に多少調整してよいが、ACとの対応が evidenceで追える名前にする。

## failure table

| case | 入力条件 | 期待される外部観測 | partial禁止対象 |
| --- | --- | --- | --- |
| control queue `Full` | queue空き0で group enqueue | `ScheduledControlError::Full`、queue状態不変、`control_overflows`増加 | queue/scheduler/vault/stamp |
| `TooLarge` | `SCHEDULED_GROUP_MAX_ITEMS + 1` 件目を push | typed `TooLarge { len, max }`、groupに入らない | queue/scheduler/vault/stamp |
| `FrameBaseMismatch` | install itemの1件が foreign base | `ScheduledControlError::FrameBaseMismatch`、何もenqueueされない | queue/scheduler/vault/stamp |
| scheduler pending `Full` | pending budget不足 | group全体の typed rejection、offending itemは `Full` | scheduler/vault/stamp/apply |
| `VaultExceeded` | vault残量不足の install group | group全体の typed rejection、offending itemは `VaultExceeded` | scheduler/vault/stamp/apply |
| `CapabilityStale` | invalidation済み generationの stamped install | group全体の typed rejection、offending itemは `CapabilityStale` | scheduler/vault/stamp/apply |
| stamp conflict | 同一plan generationの stamped install競合 | `CapabilityStale`ではなく `ParamStampConflict` | scheduler/vault/stamp/apply |
| plan generation conflict | 異なる `Arc` が vault retained generation を reuse | `PlanGenerationConflict`、Applied receipt なし | scheduler/vault/stamp/apply |
| stamp table full | stamp table残量不足 | scheduled group では独立rowを設けない。現行 invariant では stamped installも vault slotを使い、table/vault容量が同じなので vault不足が先に確定する。`ParamStampOverflow` は legacy stamped install pathの typed reportとして扱う | scheduled group固有の追加観測なし |
| `InvalidEpoch` | foreign epochの `apply_at` | typed `InvalidEpoch` report/receipt | apply/state/event |
| `ApplyInPast` | drain時 `apply_at < callback_start` | typed `ApplyInPast` report/receipt | apply/state/event/vault/stamp |

stamp conflict rowは `scheduled_group_rt_failure_rows_have_no_partial_commit` で実装する。stamp table full rowは、test-spec初版の宣言を最終実装の到達可能性に合わせて修正した。production stateを人為的に壊して unreachable branchを成功扱いしない。

## RT verification case

bridge RT testは `assert_no_alloc` の measurement window内で次を実行する。

1. 事前に scheduled groupを control queueへ入れる（setup、窓外）。
2. `PluginNode::process`を1 callback実行する（窓内）。
3. その中で control pop、group validation、core scheduler staging、必要なら exact apply、receipt production、report pushが走る。
4. testは追加した `rt_` test名が `mise run test-rt` の出力に現れたことを evidenceへ記録する。zero-matchを成功証拠にしない。

core RT testは `stage_scheduled_group` と `run_callback` を窓内に入れる。plan builder、Arc生成、scheduler生成、初回capacity確保は窓外で行う。

## compatibility regression

既存 `frame_base.rs`、`param_delivery.rs`、`midi_wiring.rs`、`e2e.rs` を成功条件を弱めず維持する。legacy callback-relative APIの明示 testとして、core legacy pendingが past dueを callback startで applyすることを確認する。これは scheduled contractの推奨 semanticではなく、legacy compatibilityの固定であることを test名とコメントで区別する。

## canonical lane

| lane | expected |
| --- | --- |
| `mise run fmt-check` | exit 0 |
| `mise run check ruviform-media-core` | exit 0 |
| `mise run lint ruviform-media-core` | exit 0 |
| `mise run test ruviform-media-core` | exit 0 |
| `mise run check ruviform-audio-plugin-bridge` | exit 0 |
| `mise run lint ruviform-audio-plugin-bridge` | exit 0 |
| `mise run test ruviform-audio-plugin-bridge` | exit 0 |
| `mise run test-rt` | exit 0。追加した `rt_` test名が実際に出力されること |
| `mise run check ruviform-audio-test` | exit 0。public surface変更の direct downstream compile check |
| `mise exec -- prek run --files <changed files>` | exit 0。環境 failureは Passにしない |

## NotRun/Unsupported の扱い

- 3OS OS-L1の macOS/Linux分はローカル Windows結果で Passにしない。merge後 CI証拠が必要。
- GUI-L2 / EXT-L3は headless scheduling/control contractに影響がない限り NotApplicable。影響が判明した場合は再判定する。
- 形式的検証は新規 proof targetを追加しない限り必須にしない。実行しない場合は NotRun/NotApplicableと理由を evidenceに記録する。
- prek/fmtの infrastructure failureは Passにしない。再実行結果または NotRun理由を残す。
