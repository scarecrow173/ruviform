# evidence/rf1319 — transport discontinuity MIDI state reconstruction 検証記録

Issue #1319 の実装契約と PR #1322 re-review で指摘された 3 件の correctness/observability defect に対するローカル検証の記録。対象 worktree は `G:\orca\workspaces\ruviform\rf1319-midi-chase`、OS は Windows、実行時 base は `origin/main` `9cf5c37be75472a805488f0975b0a30fd5095b47`。最終 head SHA は PR 本文で 40 hex 束縛する。

## 1. 正規検証 lane

| 検証 | コマンド | exit | 結果 |
| --- | --- | ---: | --- |
| フォーマット | `mise run fmt-check` | 0 | **Pass** |
| plugin-core 型チェック | `mise run check ruviform-plugin-core` | 0 | **Pass** |
| plugin-core lint (`-D warnings`) | `mise run lint ruviform-plugin-core` | 0 | **Pass** |
| plugin-core テスト | `mise run test ruviform-plugin-core` | 0 | **Pass** — lib 231 passed、integration 37 passed、doctest 37 passed、compile-fail doctest 2 passed |
| bridge 型チェック | `mise run check ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge lint (`-D warnings`) | `mise run lint ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge テスト | `mise run test ruviform-audio-plugin-bridge` | 0 | **Pass** — 計 174 passed / 1 ignored。`midi_wiring` は 26 passed / 1 ignored、doctest 2 passed |
| RT contract lane | `mise run test-rt` | 0 | **Pass** — workspace `rt_` filter で計 399 passed。`rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc` を含む |

生ログ: [package-lanes.txt](./package-lanes.txt)、[test-rt-after-revert.txt](./test-rt-after-revert.txt)。RT mutation 前の full lane も同じ 399 passed で Pass した（[test-rt-before-mutation.txt](./test-rt-before-mutation.txt)）。

## 2. Issue 検証観点の対応

| Issue #1319 の観点 | 検証 | 結果 |
| --- | --- | --- |
| seek into sustained note で skipped CC/Pitch Bend が offset 0 chase として再送される | `midi_wiring::seek_chases_latest_cc_and_pitch_bend_before_note`、`transport_bridge::tests::chase_reconstructs_latest_cc_and_pitch_bend_before_notes` | **Pass** — release → controller chase → note chase を観測 |
| loop wrap で loop start の controller state に戻る | `midi_wiring::loop_wrap_restores_loop_start_controller_state` | **Pass** — loop start 時点の CC 値が in-loop CC より先に来ることを観測 |
| 採用契約どおりの duplicate-pitch chase/release 列 | `midi_wiring::seek_duplicate_pitch_normalizes_to_one_logical_note`、`transport_bridge::tests::chase_duplicate_pitch_*` | **Pass** — 1 Note Off、最新 Note On 1 件、collapsed report |
| exact-position duplicate も defined loss として観測する | `midi_wiring::seek_exact_position_duplicate_is_accounted`、`transport_bridge::tests::chase_counts_exact_position_duplicate_collapse` | **Pass** — chase 自体は exact-position attack に所有権を持たせて suppress しつつ collapsed=1 を報告 |
| exact-at-position event を二重配送しない | `midi_wiring::seek_exact_position_controller_events_are_not_duplicated`、`transport_bridge::tests::chase_excludes_*_at_exact_position` | **Pass** — exact event と older value の chase 重複なし |
| exact-position `On → Off` dead note が pre-position sustained note を消さない | `midi_wiring::seek_exact_position_dead_note_preserves_sustained_note`、`transport_bridge::tests::chase_exact_position_dead_note_does_not_silence_sustained_note` | **Pass** — release、pre-position note chase、exact On、exact Off を観測し、後続 Stop で sustained note の Off が残ることを観測 |
| exact-position `Off → On` / offs-only ordering | `transport_bridge::tests::chase_exact_position_off_then_on_is_owned_by_window`、`chase_exact_position_off_does_not_drop_surviving_duplicate_note` | **Pass** — active に終わる exact subsequence は通常 window が所有し、active に終わらない場合だけ pre-position note を chase |
| generation mismatch で stale chase しない | `midi_wiring::mid_callback_generation_change_does_not_chase_retired_plan`、`transport_bridge::tests::chase_ignores_stale_plan_generation` | **Pass** — release only、retired generation の note/controller 再送なし |
| install boundary の valid new-generation plan を chase する | `midi_wiring::mid_callback_install_chases_valid_new_generation_plan`、`rt_install_boundary_chase_no_alloc` | **Pass** — mid-callback install 後の最初の span で release、Pitch Bend/CC chase、note chase を観測。RT no-alloc window 内でも vault lookup と chase が成立 |
| table capacity / scan budget overflow が黙った loss にならない | `midi_wiring::overflow_reports_are_observable`、`midi_wiring::scan_budget_overflow_is_observable`、`transport_bridge::tests::chase_reports_controller_table_overflow`、`chase_reports_scratch_truncation`、`chase_respects_scan_budget` | **Pass** — `ChaseStats` と `NodeReport::ChaseOverflow` で観測。budget incident は `dropped == 1` |
| Channel Pressure / Program Change / Poly Pressure の扱い明示 | `transport_bridge::tests::chase_leaves_pressure_and_program_state_unsupported`、設計メモ | **Pass** — 本 slice では未対応として再構成しないことを文書化。MIDI 2.0 per-note/registered/banked program change は対象外 |
| 既存 note release/chase・same-frame ordering regression 維持 | `midi_wiring` 26 passed、plugin-core / bridge 全対象テスト | **Pass** |
| RT allocation 追加なし・bounded scan | `rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc`、`mise run test-rt`、下記 mutation | **Pass** |

設計契約の正本は [../../docs/designs/rf1319-transport-midi-state-reconstruction.md](../../docs/designs/rf1319-transport-midi-state-reconstruction.md) と `transport_bridge.rs` の `chase_span_events` API 文書。

## 3. re-review finding の regression / mutation 証拠

PR #1322 head `53c169ae171ceb9e6984003cac70a2f1521edaa9` に対する再審査指摘への対応は次の通り。

| finding | 修正と検証 | 結果 |
| --- | --- | --- |
| exact-position duplicate が `duplicate_pitch_collapsed` を bypass する | duplicate accounting を emission suppress 判定から分離し、generation-matching prefix の active count から常に計上。`chase_counts_exact_position_duplicate_collapse` と `seek_exact_position_duplicate_is_accounted` で collapsed=1 を観測 | **Pass** |
| exact-position `On → Off` が pre-position sustained note を落とす | suppression rule を latest-on position ではなく exact-position subsequence の終了状態から導出。`chase_exact_position_dead_note_does_not_silence_sustained_note` と `seek_exact_position_dead_note_preserves_sustained_note` で fixed wire を観測 | **Pass** |
| valid new-generation plan が install boundary で silent に chase されない | callback-head active-plan snapshot を廃止し、span context の generation を `PlanVault::for_generation` で引く契約へ変更。`mid_callback_install_chases_valid_new_generation_plan` で valid generation-2 plan の CC/Pitch Bend/note chase を観測。retired-generation fail-closed test も維持 | **Pass** |
| decisive edge tests / Finding 2 mutation 検証 | 上記 3 件の unit/integration test を追加し、Finding 2 と duplicate accounting の新規 test を修正前ロジックで実行して失敗を確認 | **Pass** |

Finding 2 mutation 相当の test-first 証拠: 修正前ロジックでは `chase_exact_position_dead_note_does_not_silence_sustained_note` が `left: []`、`right: [On(60, 100)]` で失敗し、duplicate accounting test も `left: 0`、`right: 1` で失敗した（4 passed / 2 failed、[exact-position-tests-before-fix.txt](./exact-position-tests-before-fix.txt)）。修正後は同じ対象が 8 passed で Pass した（[exact-position-tests-after-fix.txt](./exact-position-tests-after-fix.txt)）。bridge 側の focused regression は 26 passed / 1 ignored である（[midi-wiring-after-reject-fix.txt](./midi-wiring-after-reject-fix.txt)）。

## 4. RT no-alloc mutation / revert 証拠

意図的に RT chase 経路へ allocation を挿入し、no-alloc oracle が検出できることを確認して revert した。mutation patch は [rt-noalloc-mutation.patch](./rt-noalloc-mutation.patch)。

| 手順 | コマンド / 変更 | 結果 |
| --- | --- | --- |
| mutation 挿入 | `scan_chase_prefix` の CC/Pitch Bend tracking 入口へ `let _rt_mutation_probe = Vec::<u8>::with_capacity(1);` を一時挿入 | — |
| mutation 下の対象 test | `mise exec -- cargo test --locked -p ruviform-plugin-core --lib transport_bridge::tests::rt_chase_span_events_no_alloc -- --exact --test-threads=1` | **Fail（検出成功）** — exit 9、`memory allocation of 1 bytes failed`、test process は `0xc0000409` で abort。ログ: [rt-noalloc-targeted-mutation.txt](./rt-noalloc-targeted-mutation.txt) |
| mutation 下の full RT lane | `mise run test-rt` | **Fail（検出成功）** — plugin-core test binary が同じ allocation failure で abort。ログ: [test-rt-mutation.txt](./test-rt-mutation.txt) |
| revert | mutation 行を除去し、対象ファイルが mutation 前 copy と byte-identical であることを確認 | — |
| revert 後の対象 test | mutation 時と同じ cargo test コマンド | **Pass** — 1 passed。ログ: [rt-noalloc-targeted-after-revert.txt](./rt-noalloc-targeted-after-revert.txt) |
| revert 後の full RT lane | `mise run test-rt` | **Pass** — 計 399 passed。ログ: [test-rt-after-revert.txt](./test-rt-after-revert.txt) |

## 5. NotRun / 対象外

| 検証 | 状態 | 理由 |
| --- | --- | --- |
| `check-full` / `lint-full` / `test-full` / `verify-full`、Feature Matrix、MSRV、3OS 横断 | **NotRun** | `POLICIES.md` §5 に従い、変更範囲比例のローカル lane を実施。全体回帰は Daily Full CI / 手動 Full CI に委譲 |
| AudioLens / Synvelis consumer lane | **NotRun** | Issue #1319 は consumer test 更新と rev pin bump を対象外とし、worker boundary も ruviform 内に限定。今回は additive な API / 契約拡張であり、RF 内契約テストで検証した |
| `ruviform-media-core` の `check` / `lint` / `test` | **NotRun** | `MidiEvent` 型・`NoteLedger` 実装・`Cargo.lock` は未変更。Issue の条件付き lane には該当しない |
| real OS MIDI device manual opt-in test (`real_midi_device_drives_input_tx_to_stage`) | **NotRun** | OS MIDI input device を要求する manual opt-in test。`midi_wiring` では従来どおり 1 ignored として報告される |
| OS MIDI backend、実 MIDI device、VST3/CLAP ABI、GUI | **NotRun** | Issue #1319 の対象外。wire ABI、OS backend、GUI は変更していない |
