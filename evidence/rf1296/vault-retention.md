# evidence/rf1296 — vault retention / eviction（slice B + Judge 指摘修正）の検証記録

Issue #1296 slice B の実装記録。PR #1311（slice A）に続き、(2) vault-full reject 経路の RT destructor hazard と (4) `ChunkPlanVault` の枯渇・replaced-plan eviction 欠如を `crates/ruviform-audio-plugin-bridge` で修正した。Judge REJECT 指摘（capacity == 1 で still-active newest plan を evict し得る interleaving）も同 PR head で修正済み。

- OS: Windows（`G:\orca\workspaces\ruviform\rf1296-vault-retention` worktree）
- 対象 SHA（実走時点）: `wip/1296-vault-retention` @ `c5e80012` + 本修正 commit
- PR: https://github.com/scarecrow173/ruviform/pull/1317 （non-draft、`Refs #1296`、未マージ）
- 方針: `POLICIES.md` §5 — 変更範囲に比例した lane。`*-full`・Feature Matrix・MSRV・3OS 横断は Daily/手動 Full CI へ委譲。

## 採用した retention / eviction 契約

- `PlanVault` / `ChunkPlanVault` は bounded `ruviform_rt::channel` の `Producer` 半分を保持し、`PluginNodeControl` が `Consumer` 半分を `drain_reports_with_loss` で drain する。reject・evict された plan `Arc` の destructor は必ず non-RT 側で走る（`ruviform_audio` の `PlanSwap`/`Retirer` と同じ ownership 分割を raw channel で実装し、満杯時に値を返せる `try_push` で fail-closed にした）。
- `PlanVault` は hold-forever bounded（capacity 64）のまま。`install()==false` の reject `Arc` は caller が `vault.retire(plan)` で非 RT へ handoff する。retire channel 満杯時は `mem::forget` + `plan_retire_overflows` 計数（`ruviform_rt::Retirer` の leak-on-full 方針と同じ、RT drop はしない）。
- `ChunkPlanVault` は section-rate reinstall に耐えるよう oldest-first FIFO eviction を行う。最新 install は常に末尾（= node の single active slot）に置かれ、`Arc::ptr_eq` の既 vaulted plan 再 install は位置を末尾へ refresh する。
- **Judge 指摘修正**: `install` は `plans.len() <= 1`（= 唯一の entry が active plan の keep-alive、front==back）または retire channel 満杯のとき `false` を返す defined retryable rejection とし、vault を変更しない。capacity ≥ 2 では victim は常に front で active entry（back）と一致しないため、全公開 capacity で「active plan の最後の参照が RT drop にならない」が成立する。capacity 0 は全 install が reject される defined 動作。
- retire channel 自体の飽和（hand-off 不能な `Arc`）は `mem::forget` + `plan_retire_overflows` / `chunk_plan_retire_overflows`（`NodeStatusSnapshot` 新規 field）で観測可能にする。

## 1. 検証 lane 実走記録

| 検証 | コマンド | OS | exit | 結果 |
| --- | --- | --- | --- | --- |
| フォーマット | `mise run fmt-check` | Windows | 0 | **Pass** |
| 型チェック（変更本体） | `mise run check ruviform-audio-plugin-bridge` | Windows | 0 | **Pass** |
| Lint（`-D warnings`） | `mise run lint ruviform-audio-plugin-bridge` | Windows | 0 | **Pass** |
| テスト（変更本体・新規 behavior test 含む） | `mise run test ruviform-audio-plugin-bridge` | Windows | 0 | **Pass** — lib 42 tests + 全 integration suite pass（`control_chunk_delivery` 13 tests、下記 §2 参照） |
| 下流 crate（公開契約接触のため slice A 時点で実施済み） | `mise run check/lint/test ruviform-audio` | Windows | 0 | **Pass**（本修正は内部 vault 挙動 + doc/test のみで公開 API 変更なし。bridge lane 再実走で代替） |

## 2. 受入条件 ↔ 検証の対応表

| Issue #1296 slice B / Judge 指摘 | 検証 | 結果 |
| --- | --- | --- |
| (2) vault-full reject が RT thread 上で plan destructor を踏まない | `plan_vault_full_reject_retires_plan_off_rt`（`tests/control_chunk_delivery.rs`）— `PlanVault` 満杯 reject 後、`AllocDisabler` の no-alloc window 内 `process` が abort せず、rejected `Arc` は `drain_reports` で non-RT 解放されることを weak ref で確認。修正前は RT 側 dealloc で abort していた | **Pass** |
| (4) replaced plan が defined retention/eviction へ収束し枯渇しない | `chunk_vault_evicts_oldest_without_exhaustion` — vault bound の 2 倍超（136 件）の distinct install が report drain 併用で `ChunkPlanVaultExceeded` 0 件、oldest から順に非 RT で解放、最新 plan が active のまま delivery 継続。`chunk_vault_evicts_oldest_at_capacity_boundary` — 65 件目 install が plan #1 を retirement channel 経由で evict | **Pass** |
| retire channel 飽和時も defined rejection（RT drop/leak しない） | `chunk_vault_rejects_when_retirement_channel_saturated` — channel 満杯下での install は `ChunkPlanVaultExceeded` + `chunk_vault_overflows` で defined reject、active plan は delivery 継続、no-alloc window 内 | **Pass** |
| **Judge 指摘**: capacity == 1 で still-active newest plan を evict しない | `chunk_vault_capacity_one_never_evicts_the_active_plan` — capacity 1 vault で 2 件目 install が active plan の vault entry を evict しないことを `ptr_eq` + no-alloc slot-swap で直接検証。**修正前 red 確認済み**（`the still-active plan must never be the eviction victim` で fail）、修正後 pass | **Pass** |
| eviction が capacity ≥ 2 で oldest-first に機能し newest を保持 | `chunk_vault_capacity_two_evicts_oldest_keeps_newest` — capacity 2 vault で install ごとに厳密に最古 entry のみ retire され、最新 install は vaulted に残る | **Pass** |
| RT no-alloc regression 維持 | `rt_chunk_plan_merge_process_does_not_alloc` / `rt_param_dispatch_no_alloc` / `rt_scheduled_group_drain_stage_apply_report_no_alloc` / `rt_control_delivery_poc_paths_do_not_allocate` 全 pass | **Pass** |

## 3. 実施していない検証（NotRun と理由）

| 検証 | 状態 | 理由・後続 |
| --- | --- | --- |
| `check-full`/`lint-full`/`test-full`/`build-full`/`verify-full`・Feature Matrix・MSRV・3OS 横断 | **NotRun** | `POLICIES.md` §5 — 変更範囲比例の原則により Daily Full CI・手動 Full CI に委譲 |
| Synvelis / AudioLens consumer lane | **NotRun** | PR #1317 body の Consumer 影響分類どおり no impact（Synvelis は変更面を参照せず、AudioLens は bridge 非依存）。本修正は公開 API を変えない内部挙動修正 |
| 実 plugin host での長時間 soak（retire channel drain cadence 実測） | **NotRun** | `drain_reports` の呼出 cadence は consumer 責務。飽和は `*_retire_overflows` counter で観測可能 |
