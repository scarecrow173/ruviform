# evidence/rf1296 — rt no-alloc lane / intra-doc link の再検証記録（slice A 再確認）

Issue #1296 の残件として dispatch された 2 項目（rt no-alloc lane gap、`MAX_MERGE_SOURCES` intra-doc link）について、現行 `origin/main` での状態を再検証した記録。**結論: 両項目とも PR #1311（merge `3e2a7325`、commit `7567b56d`）で main に着地済みであり、本 head での追加コード変更は不要だった。** 本 PR はコード差分を持たず、再検証の証跡のみを記録する。

- OS: Windows（`G:\orca\workspaces\ruviform\rf1296-rt-noalloc` worktree）
- 対象 SHA（実走時点）: `scarecrow173/rf1296-rt-noalloc` @ `eedf5a86e0f453fd7c85bcec4d96b4e40899c75a`（= `origin/main`）
- Issue: https://github.com/scarecrow173/ruviform/issues/1296 （CLOSED）
- 関連 PR: #1311（slice A: 本 2 項目、merged）、#1317（slice B: vault retention/eviction、merged）
- 方針: `POLICIES.md` §5 — 変更範囲に比例した lane。

## 1. 項目ごとの現行状態

| Issue #1296 項目 | dispatch 時の前提 | 現行 main の実態 | 判定 |
| --- | --- | --- | --- |
| (1) rt no-alloc lane gap — `PluginNode::process` + installed chunk plan の 7-source merge に `assert_no_alloc` 実測 test がない | test 未存在 | `tests/control_chunk_delivery.rs` の `rt_chunk_plan_merge_process_does_not_alloc`（L933-）が `build_rt_rig` → `GraphRuntime::process` → `PluginNode::process` → `run_callback` → `run_call` の実 RT 経路を通し、`[evict, release, chase, gated plan, priming, chunks, live]` の 7 source merge（`node.rs` L873-881）を `assert_no_alloc` + `AllocDisabler` 配下で実走する。atomics-only `RtPlugin` で fixture bookkeeping の alloc を排除済み | **既に充足**（#1311 で追加済み） |
| (3) 壊れた intra-doc link — `control.rs:150` 付近の `[`crate::MAX_MERGE_SOURCES`]` が未 re-export で rustdoc warning | link 破損が残存 | `control.rs` L154 は `[`ruviform_plugin_core::MAX_MERGE_SOURCES`]` に修正済み（`plugin-core` が `MAX_MERGE_SOURCES` を re-export）。同 commit で `ControlDeliveryClass` link も `ruviform_plugin_core::` へ修正済み | **既に充足**（#1311 で修正済み） |

## 2. 検証 lane 実走記録（本 head、コード無変更）

| 検証 | コマンド | OS | exit | 結果 |
| --- | --- | --- | --- | --- |
| フォーマット | `mise run fmt-check` | Windows | 0 | **Pass** |
| 型チェック | `mise run check ruviform-audio-plugin-bridge` | Windows | 0 | **Pass** |
| Lint（`-D warnings`） | `mise run lint ruviform-audio-plugin-bridge` | Windows | 0 | **Pass** |
| テスト（変更本体・全 integration suite） | `mise run test ruviform-audio-plugin-bridge` | Windows | 0 | **Pass** — lib 42 tests + `control_chunk_delivery` 13 tests（`rt_chunk_plan_merge_process_does_not_alloc` 含む）他全 suite pass、doctest 2 pass |
| rustdoc warning 確認 | `mise exec -- cargo doc -p ruviform-audio-plugin-bridge --no-deps` | Windows | 0 | `MAX_MERGE_SOURCES` / `ControlDeliveryClass` link は解決済み。残る warning は #1311 が記録した pre-existing 3 件のみ（下記 §4） |

## 3. mutation / revert 証拠（rt no-alloc oracle の検出能力）

既存 test が「実際に RT 経路を通り allocation を検出できる」ことを、意図的 mutation で確認した。

| 手順 | 内容 | 結果 |
| --- | --- | --- |
| mutation 挿入 | `src/node.rs` `CallSink::merge_window` 先頭に `let _mutation_probe = Vec::<u8>::with_capacity(64);` を一時挿入（7-source merge 呼出の直上、RT callback 内） | — |
| mutation 下で対象 test 実行 | `mise exec -- cargo test --locked -p ruviform-audio-plugin-bridge --test control_chunk_delivery rt_chunk_plan_merge_process_does_not_alloc` | **Fail（検出成功）** — `memory allocation of 64 bytes failed` で test binary が abort（exit `0xc0000409`）。`assert_no_alloc`/`AllocDisabler` が RT 経路内の heap alloc を捕捉したことを確認 |
| revert | `git checkout -- crates/ruviform-audio-plugin-bridge/src/node.rs`（`git status` clean、diff なし） | — |
| revert 後の再確認 | 同一 filter で test 再実行 | **Pass**（`rt_chunk_plan_merge_process_does_not_alloc ... ok`） |

## 4. 残存する pre-existing rustdoc warning（本 slice 対象外・未修正）

`cargo doc` が報告する 3 warning はいずれも #1296 項目 (3) とは別の link で、#1311 が「pre-existing」として記録・許容したままのもの。default branch 由来の既知事項であり、本 slice の境界（`MAX_MERGE_SOURCES` link 修正）を超えるため変更していない。別 Issue 化の要否は Coordinator 判断に委ねる。

- `src/lib.rs:8` — `[`BusDescriptor`]` 未解決
- `src/lib.rs:9` — `[`PortDef`]` 未解決
- `src/node.rs:1035` — `[`PluginNode::new`]` が private item への link

## 5. 実施していない検証（NotRun と理由）

| 検証 | 状態 | 理由・後続 |
| --- | --- | --- |
| `check-full`/`lint-full`/`test-full`/`build-full`/`verify-full`・Feature Matrix・MSRV・3OS 横断 | **NotRun** | `POLICIES.md` §5 — 変更範囲比例の原則により Daily Full CI・手動 Full CI に委譲。本 PR は `.md` のみの差分 |
| Synvelis / AudioLens consumer lane | **NotRun** | コード差分なし（evidence `.md` のみ）のため consumer 影響なし |
| evict/release/chase/live source が非空の merge 経路の no-alloc 計測 | **NotRun** | 現行 test は 7 source 枠を全て通すが MIDI ledger / live input leg を持たず当該 source は空。#1311 が定めた slice A の範囲は充足済み。非空 source での追加計測が必要なら別 Issue で扱う |
