# evidence/rf1319 — transport discontinuity MIDI state reconstruction 検証記録

Issue #1319、PR #1322 round-1 re-review、round-2 re-review で指摘された correctness/observability defect に対するローカル検証の記録。対象 worktree は `G:\orca\workspaces\ruviform\rf1319-midi-chase`、OS は Windows。round-2 base は `origin/main` `9cf5c37be75472a805488f0975b0a30fd5095b47`、round-1 verified head は `4683ed323fec0523568874614b7e21c45305ce95`。最終 head SHA は PR 本文で 40 hex 束縛する。

## 1. round-2 正規検証 lane

| 検証 | コマンド | exit | 結果 |
| --- | --- | ---: | --- |
| フォーマット | `mise run fmt-check` | 0 | **Pass** |
| plugin-core 型チェック | `mise run check ruviform-plugin-core` | 0 | **Pass** |
| plugin-core lint (`-D warnings`) | `mise run lint ruviform-plugin-core` | 0 | **Pass** |
| plugin-core テスト | `mise run test ruviform-plugin-core` | 0 | **Pass** — lib 233 passed、integration 37 passed、doctest 37 passed、compile-fail doctest 2 passed を含む計 309 passed |
| bridge 型チェック | `mise run check ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge lint (`-D warnings`) | `mise run lint ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge テスト | `mise run test ruviform-audio-plugin-bridge` | 0 | **Pass** — 計 180 passed / 1 ignored。`midi_wiring` は 31 passed / 1 ignored、`scheduled_control` は 10 passed |
| RT contract lane | `mise run test-rt` | 0 | **Pass** — workspace `rt_` filter で計 400 passed。`rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc`、`rt_scheduled_group_drain_stage_apply_report_no_alloc` を含む |

生ログ: [round2-fmt-check.txt](./round2-fmt-check.txt)、[round2-check-plugin-core.txt](./round2-check-plugin-core.txt)、[round2-lint-plugin-core.txt](./round2-lint-plugin-core.txt)、[round2-test-plugin-core.txt](./round2-test-plugin-core.txt)、[round2-check-audio-plugin-bridge.txt](./round2-check-audio-plugin-bridge.txt)、[round2-lint-audio-plugin-bridge.txt](./round2-lint-audio-plugin-bridge.txt)、[round2-test-audio-plugin-bridge.txt](./round2-test-audio-plugin-bridge.txt)、[round2-test-rt.txt](./round2-test-rt.txt)。

## 2. round-2 blocker の採用契約と decisive evidence

| blocker | 採用契約 / 修正 | decisive test | 結果 |
| --- | --- | --- | --- |
| 1. exact-position surviving duplicate が unrelated same-source event の後ろで消える | 優先順位を明示する。同一 note identity の same-source authored order は因果関係なので交差しない。一方、無関係な same-source event は cross-source release/retrigger fail-safe に優先しない。衝突する Off は最初の cross-source same-key Note On の直前までだけ移動し、それ以上は release ordering を乱さない | core `merge_off_priority_crosses_unrelated_same_source_key`、bridge `seek_exact_position_off_after_unrelated_key_preserves_chased_survivor` | **Pass** — source 列 `[release, chase, plan]` で provenance `[0, 2, 1, 2]`、wire は release Off60、plan Off60、chased On60、On64。後続 Stop でも key 60 が release される |
| 2. multiple exact-position Note On の collapse report が wire と矛盾する | exact-position attack は普通の authored plan event として plan window がそのまま配送し、chase は rewrite しない。したがって reconstruction collapse にも数えない。collapse accounting は strictly pre-position の surviving active attack だけを対象にし、exact-position active subsequence が logical attack を所有するときは pre-position survivor 全件、所有しないときは generated chase が代表する 1 件を除く excess を数える | core `chase_does_not_count_ordinary_exact_position_ons_as_collapsed`、bridge `seek_multiple_exact_position_ons_are_not_reported_as_collapsed` | **Pass** — exact-position `On60 vel80` / `On60 vel90` は両方配送され、`duplicate_pitch_collapsed == 0` |
| 3. retired-generation vault collision | plan generation は node lifetime の plan identity。hold-forever vault で generation を一意にできるのは同一 `Arc` の再 install だけなので、異なる `Arc` による retained generation reuse は scheduler/vault/stamp へ partial effect を残す前に拒否する。legacy/stamped install は `NodeReport::PlanGenerationConflict`、atomic scheduled group は `ScheduledControlRejectionKind::PlanGenerationConflict`。stamped namespace にも衝突する場合は既存のより具体的な `ParamStampConflict` を優先する | bridge `retained_generation_reuse_by_different_plan_is_rejected`、`retained_generation_reuse_by_identical_arc_is_valid`、`scheduled_group_rejects_retained_generation_reuse` | **Pass** — A gen1 retire 後の C gen1 は Applied receipt なしで report/counter に残り、同一 `Arc` の gen1 再 install は追加 vault slot を消費せず install boundary chase できる。scheduled group は atomic に reject される |
| interaction. install boundary × duplicate pitch | install-boundary chase でも同じ duplicate-pitch defined-loss 契約を使う | bridge `mid_callback_install_duplicate_pitch_normalizes_and_reports` | **Pass** — overlap は 1 logical note に正規化され、collapse が report される |

round-2 focused 生ログ: [round2-blocker1-after-fix.txt](./round2-blocker1-after-fix.txt)、[round2-blocker2-after-fix.txt](./round2-blocker2-after-fix.txt)、[round2-blocker3-after-fix.txt](./round2-blocker3-after-fix.txt)、[round2-install-boundary-duplicate-after-fix.txt](./round2-install-boundary-duplicate-after-fix.txt)。

mutation / test-first 証拠: blocker 1 は修正前の bridge test が `[Off60, On60, On64, Off60]` を返して失敗した（[round2-mixed-key-ordering-before-fix.txt](./round2-mixed-key-ordering-before-fix.txt)）。blocker 2 は修正前の core test が `duplicate_pitch_collapsed == 1` を返して失敗した（[round2-exact-ons-before-fix.txt](./round2-exact-ons-before-fix.txt)）。

## 3. round-1 finding と既存 regression の維持

| round-1 finding / Issue 観点 | round-2 での状態 |
| --- | --- |
| exact-position duplicate accounting を suppression 前に行う | **維持** — `chase_counts_exact_position_duplicate_collapse`、`seek_exact_position_duplicate_is_accounted` が canonical lane で Pass。round-2 では multiple exact-position On を ordinary delivery とみなす契約だけを追加した |
| ordering-aware exact-position subsequence | **維持** — `chase_exact_position_dead_note_does_not_silence_sustained_note`、`chase_exact_position_off_then_on_is_owned_by_window`、`seek_exact_position_dead_note_preserves_sustained_note` が Pass |
| install boundary で valid new-generation plan を chase する | **維持** — `mid_callback_install_chases_valid_new_generation_plan`、`rt_install_boundary_chase_no_alloc` が Pass |
| retired-generation fail-closed filtering | **維持** — `mid_callback_generation_change_does_not_chase_retired_plan`、`chase_ignores_stale_plan_generation` が Pass |
| skipped CC/Pitch Bend backward scan / loop wrap controller state | **維持** — `seek_chases_latest_cc_and_pitch_bend_before_note`、`loop_wrap_restores_loop_start_controller_state`、core CC/Pitch Bend tests が Pass |
| exact-at-position event の二重配送禁止 | **維持** — `seek_exact_position_controller_events_are_not_duplicated`、`chase_excludes_*_at_exact_position` が Pass |
| capacity / scan budget overflow observability | **維持** — `overflow_reports_are_observable`、`scan_budget_overflow_is_observable`、`chase_reports_controller_table_overflow`、`chase_reports_scratch_truncation`、`chase_respects_scan_budget` が Pass |
| Channel Pressure / Program Change / Poly Pressure 未対応の明示 | **維持** — `chase_leaves_pressure_and_program_state_unsupported` と設計メモが Pass。MIDI 2.0 per-note/registered/banked program change は対象外 |
| same-source dead note ordering | **維持** — `merge_preserves_same_frame_play_then_release_within_one_source` が Pass。round-2 の blocker 1 で交差を許したのは無関係 event に対してだけであり、same-source same-identity order は不変 |

round-1 focused ログは [exact-position-tests-before-fix.txt](./exact-position-tests-before-fix.txt)、[exact-position-tests-after-fix.txt](./exact-position-tests-after-fix.txt)、[midi-wiring-after-reject-fix.txt](./midi-wiring-after-reject-fix.txt) に残す。

## 4. RT no-alloc mutation / revert 証拠

round-1 で意図的に RT chase 経路へ allocation を挿入し、no-alloc oracle が検出できることを確認して revert した。mutation patch は [rt-noalloc-mutation.patch](./rt-noalloc-mutation.patch)。round-2 でも `mise run test-rt` が最終コードで Pass した。

| 手順 | コマンド / 変更 | 結果 |
| --- | --- | --- |
| mutation 挿入 | `scan_chase_prefix` の CC/Pitch Bend tracking 入口へ `let _rt_mutation_probe = Vec::<u8>::with_capacity(1);` を一時挿入 | — |
| mutation 下の対象 test | `mise exec -- cargo test --locked -p ruviform-plugin-core --lib transport_bridge::tests::rt_chase_span_events_no_alloc -- --exact --test-threads=1` | **Fail（検出成功）** — exit 9、`memory allocation of 1 bytes failed`、test process は `0xc0000409` で abort。ログ: [rt-noalloc-targeted-mutation.txt](./rt-noalloc-targeted-mutation.txt) |
| mutation 下の full RT lane | `mise run test-rt` | **Fail（検出成功）** — plugin-core test binary が同じ allocation failure で abort。ログ: [test-rt-mutation.txt](./test-rt-mutation.txt) |
| revert | mutation 行を除去し、対象ファイルが mutation 前 copy と byte-identical であることを確認 | — |
| revert 後の対象 test | mutation 時と同じ cargo test コマンド | **Pass** — 1 passed。ログ: [rt-noalloc-targeted-after-revert.txt](./rt-noalloc-targeted-after-revert.txt) |
| revert 後の round-1 full RT lane | `mise run test-rt` | **Pass** — 計 399 passed。ログ: [test-rt-after-revert.txt](./test-rt-after-revert.txt) |
| round-2 最終 full RT lane | `mise run test-rt` | **Pass** — 計 400 passed。ログ: [round2-test-rt.txt](./round2-test-rt.txt) |

round-2 で追加した merge priority scan、exact-position accounting、vault generation scan はいずれも固定長 table / vault capacity に比例する bounded scan であり、RT path で新規 allocation を行わない。`rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc`、scheduled group RT no-alloc test がこの契約をカバーする。

## 5. NotRun / 対象外

| 検証 | 状態 | 理由 |
| --- | --- | --- |
| `check-full` / `lint-full` / `test-full` / `verify-full`、Feature Matrix、MSRV、3OS 横断 | **NotRun** | `POLICIES.md` §5 に従い、変更範囲比例のローカル lane を実施。全体回帰は Daily Full CI / 手動 Full CI に委譲 |
| AudioLens / Synvelis consumer lane | **NotRun** | Issue #1319 は consumer test 更新と rev pin bump を対象外とし、worker boundary も ruviform 内に限定。additive な API / 契約拡張を RF 内契約テストで検証した |
| `ruviform-media-core` の個別 `check` / `lint` / `test` | **NotRun** | 同 crate の実装・`Cargo.lock` は未変更。Issue の条件付き lane には該当しない。bridge/core 側 compile と `test-rt` の workspace 実行で integration を確認した |
| real OS MIDI device manual opt-in test (`real_midi_device_drives_input_tx_to_stage`) | **NotRun** | OS MIDI input device を要求する manual opt-in test。`midi_wiring` では従来どおり 1 ignored として報告される |
| OS MIDI backend、実 MIDI device、VST3/CLAP ABI、GUI | **NotRun** | Issue #1319 の対象外。wire ABI、OS backend、GUI は変更していない |

設計契約の正本は [../../docs/designs/rf1319-transport-midi-state-reconstruction.md](../../docs/designs/rf1319-transport-midi-state-reconstruction.md)、`transport_bridge.rs` の `chase_span_events` API 文書、`event.rs` の merge ordering 文書、`control.rs` / `vault.rs` の generation identity 文書。
