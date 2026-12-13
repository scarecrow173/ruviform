# evidence/rf1319 — transport discontinuity MIDI state reconstruction 検証記録

Issue #1319、PR #1322 round-4 re-review で指摘された merge ordering solver / vault install API defect に対するローカル検証の記録。対象 worktree は `G:\orca\workspaces\ruviform\rf1319-midi-chase`、OS は Windows。round-4 base は `origin/main` `9cf5c37be75472a805488f0975b0a30fd5095b47`、round-4 開始時 head は `40cb3b786964be5a500d2a6a7854793e2a79a6f7`。

round-4 validation implementation head は `6b55dd3b5c0e6169dfeb6cd2bd3c4849cf7ca664` である。この commit に round-4 の code、regression test、設計契約が入る。Git commit object の hash には tree を経由してファイル内容自体が入るため、ある commit が自分自身の SHA をその commit 内のファイルへ含めることはできない。このため本ファイルには validation 対象の implementation head を記録する。この evidence metadata を追加する commit が最終 PR head になっても、implementation head との差分は `evidence/rf1319/` の記録だけである。

## 1. round-4 正規検証 lane

| 検証 | コマンド | exit | 結果 |
| --- | --- | ---: | --- |
| フォーマット | `mise run fmt-check` | 0 | **Pass** |
| plugin-core 型チェック | `mise run check ruviform-plugin-core` | 0 | **Pass** |
| plugin-core lint (`-D warnings`) | `mise run lint ruviform-plugin-core` | 0 | **Pass** |
| plugin-core テスト | `mise run test ruviform-plugin-core` | 0 | **Pass** — 計 318 passed / 1 ignored。lib 242 passed、integration 4/11/14/8 passed、doctest 37 passed、compile-fail doctest 2 passed |
| bridge 型チェック | `mise run check ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge lint (`-D warnings`) | `mise run lint ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge テスト | `mise run test ruviform-audio-plugin-bridge` | 0 | **Pass** — 計 184 passed / 1 ignored。`midi_wiring` は 34 passed / 1 ignored、`scheduled_control` は 10 passed |
| RT contract lane | `mise run test-rt` | 0 | **Pass** — workspace `rt_` filter で計 400 passed。`rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc`、`rt_scheduled_group_drain_stage_apply_report_no_alloc` を含む |

生ログ: [round4-fmt-check.txt](./round4-fmt-check.txt)、[round4-check-plugin-core.txt](./round4-check-plugin-core.txt)、[round4-lint-plugin-core.txt](./round4-lint-plugin-core.txt)、[round4-test-plugin-core.txt](./round4-test-plugin-core.txt)、[round4-check-audio-plugin-bridge.txt](./round4-check-audio-plugin-bridge.txt)、[round4-lint-audio-plugin-bridge.txt](./round4-lint-audio-plugin-bridge.txt)、[round4-test-audio-plugin-bridge.txt](./round4-test-audio-plugin-bridge.txt)、[round4-test-rt.txt](./round4-test-rt.txt)。exit 集約は [round4-lane-status.txt](./round4-lane-status.txt)。

## 2. round-4 Blocker 1 — deterministic partial-order solver

採用契約は次のとおり。same-offset run は greedy な局所移動で処理せず、3 種類の explicit constraint に対する deterministic topological sort で解く。

1. same-source authored order は unrelated key を含む hard causal constraint とし、反転しない。
2. generated source 内でも、同一 note identity の note-state order は hard constraint とする。
3. source が異なり note identity が一致する Note Off → Note On を fail-safe constraint とする。

ready event の tie-break は stable merge input order、つまり固定 source 順と source 内 sequence 順である。fail-safe edge と hard edge が cycle を閉じる degenerate case では、stable input order 上最初の hard-ready unresolved event を emit して topological sort を再開する。この fallback が犠牲にするのはその event を blocking していた fail-safe edge だけであり、authored order と generated same-identity order は反転しない。key-insensitive frontier は存在しない。

| 要求 coverage | test | 結果 |
| --- | --- | --- |
| satisfiable counterexample (a): normal playback plan `[On60]`、live `[On64, Off60]` | `merge_normal_playback_satisfies_fail_safe_without_crossing_live_order` | **Pass** — live authored order `On64 → Off60` を保ち、provenance `[1, 1, 0]` で Off60 が plan On60 より前に来る |
| satisfiable counterexample (b): generated `[On60, Off60]`、authored `[On64, Off60]` | `merge_generated_authored_interleave_satisfies_fail_safe_chain` | **Pass** — unique topological chain `On64(A) → Off60(A) → On60(G) → Off60(G)`、provenance `[1, 1, 0, 0]` |
| genuinely unsatisfiable generated/authored cycle | `merge_unsatisfiable_generated_authored_cycle_uses_hard_causal_stable_fallback` | **Pass** — stable input order の hard-ready fallback。両 source の hard `On → Off` は保ち、wire へ solver metadata を漏らさない |
| 3+ interleaved keys exact-off | `merge_three_interleaved_key_exact_offs_all_reach_their_chase_ons` | **Pass** — key 60/64/67 の release Off と exact plan Off が対応する chase On より前。plan source の unrelated authored sequence も保存 |
| off-on-off chain across keys | `merge_off_on_off_chain_across_keys_is_topologically_ordered` | **Pass** — `Off64(G) → On64(A) → Off60(A) → On60(G)`。authored `On64 → Off60` は保存 |
| exact Off → On retrigger/chase interaction at bridge level | `seek_exact_position_off_on_retrigger_orders_release_before_new_attack` | **Pass** — seek span wire は generated teardown Off60、authored exact Off60、authored retrigger On60。後続 Stop は 1 件だけ release する |
| round-3 two-key regression の保持 | `merge_generated_two_key_exact_offs_reach_their_chase_ons`、`seek_two_key_exact_offs_preserve_both_chased_survivors` | **Pass** — exact plan authored order を保ち、両 key の survivor が残る |

### solver mutation evidence

fail-safe edge predicate を恒偽へ変える mutation を入れると、round-4 の satisfiable counterexample test が両方とも検出した。mutation は byte-identical に revertし、focused solver test は revert後に passする。

| mutation | 対象 test | 結果 |
| --- | --- | --- |
| `fail_safe_edge` を恒偽化 | `merge_normal_playback_satisfies_fail_safe_without_crossing_live_order` | **Fail（検出成功）** — provenance は `[0, 1, 1]` に戻り、期待 `[1, 1, 0]` と不一致。exit 101。ログ: [round4-failsafe-mutation-red.txt](./round4-failsafe-mutation-red.txt) |
| 同じ mutation | `merge_generated_authored_interleave_satisfies_fail_safe_chain` | **Fail（検出成功）** — provenance は `[0, 0, 1, 1]` に戻り、期待 `[1, 1, 0, 0]` と不一致。exit 101 |
| byte-identical revert | focused solver 5 tests | **Pass** — normal playback、generated/authored interleave、cycle fallback、3-key、cross-key chain がすべて exit 0。revert 確認: [round4-failsafe-mutation-revert.txt](./round4-failsafe-mutation-revert.txt)、green: [round4-failsafe-after-revert-green.txt](./round4-failsafe-after-revert-green.txt) |

### worst-case solver timing

manual ignored probe `merge_solver_maximum_node_run_timing_probe` は、node merge capacity の upper bound を 1 つの same-offset run へ集約する。7 sources × 736 events = 5,152 events であり、内訳は default merge capacity `2·256 + 2·128 + 256 + 32 + 4096` に対応する。probe は release mode で `merge_call_events_with_generated_sources` を実行し、dense alternating same-key input に対する solver cost を測る。

| run | events | elapsed |
| --- | ---: | ---: |
| canonical evidence run | 5,152 | 176,204 µs |
| repeat 2 | 5,152 | 307,731 µs |
| repeat 3 | 5,152 | 256,944 µs |

ログ: [round4-ordering-timing.txt](./round4-ordering-timing.txt)。この値は shared Windows host 上の wall-clock evidence であり、RT deadline 適合の証明ではない。RT allocation contract は別途 `rt_midi_wiring_no_alloc` と `mise run test-rt` が passしている。solver は fixed scratch 上で allocation せず、same-offset run について `O(run²)` bounded である。

## 3. round-4 Blocker 2 — checked-install-only vault

legacy consuming boolean `PlanVault::install` は削除した。`PlanVault::install_checked` が唯一の install API であり、capacity full と generation conflict を `PlanVaultInstallRejection` で区別する。checked API は input `Arc` を borrow するため、rejection が caller の最後の参照を RT-facing install path の内側で drop することはない。caller は rejection を観測した上で `PlanVault::retire` などの非 RT boundary を選べる。

| coverage | test / evidence | 結果 |
| --- | --- | --- |
| generation conflict と capacity full の区別 | `plan_vault_install_checked_distinguishes_generation_conflict_from_full` | **Pass** — same-`Arc` reuse は idempotent、different-`Arc` same-generation は `GenerationConflict`、capacity full は `Full` |
| vault-global generation identity | `retained_generation_reuse_by_different_plan_is_rejected`、`retained_generation_reuse_by_identical_arc_is_valid` | **Pass** — retired generation を含め、different-`Arc` reuse は reject、identical `Arc` は valid |
| public API surface | `crates/ruviform-audio-plugin-bridge/src/vault.rs` | **Pass** — boolean consuming install は存在せず、checked install APIだけが残る |
| design contract | `docs/designs/rf1319-transport-midi-state-reconstruction.md` | **Pass** — checked-only install、retry semantics、stamped strictness を明記 |

round-3 の generation mutation evidence は引き続き [round3-blocker3-generation-mutation-red.txt](./round3-blocker3-generation-mutation-red.txt) と [round3-blocker3-generation-after-revert-green.txt](./round3-blocker3-generation-after-revert-green.txt) に残る。round-4 は API surface を狭めただけであり、generation identity rule 自体は変更していない。

## 4. round-1 〜 round-3 contract の保持

| 既存 contract | round-4 状態 |
| --- | --- |
| exact-position duplicate accounting（suppression 前に計上） | 維持。`seek_exact_position_duplicate_is_accounted` を含む `midi_wiring` 34 passed |
| ordering-aware exact subsequence（dead pair で sustained note を落とさない） | 維持。`seek_exact_position_dead_note_preserves_sustained_note` pass |
| install-boundary で valid new-generation plan を chase | 維持。`mid_callback_install_chases_valid_new_generation_plan` pass |
| retired generation fail-closed | 維持。generation 一致 event だけを scanし、vault に該当 generation がなければ chase は空 |
| generation reuse は同一 `Arc` のみ valid | 維持。vault-global checked install が唯一の direct vault install API |
| exact-position attacks は ordinary authored plan events | 維持。複数 exact On を collapse accounting へ誤計上しない |
| two-key exact-off independent constraint | 維持。round-3 core/bridge regression pass |
| CC/Pitch Bend bounded backward scan | 変更なし。canonical bridge/core tests pass |
| capacity/budget overflow reporting | 変更なし。`ChaseOverflow` / `ChaseDuplicatePitchCollapsed` 分離を維持 |
| RT bounded/no-alloc | 維持。`test-rt` 400 passed |
| `ScheduledEvent::source_sequence` semantics | 変更なし。same-source authored order が causal ordering key である既存意味論を merge 側が侵さない |

round-3 の canonical evidence は [round3-test-plugin-core.txt](./round3-test-plugin-core.txt)、[round3-test-audio-plugin-bridge.txt](./round3-test-audio-plugin-bridge.txt)、[round3-test-rt.txt](./round3-test-rt.txt) に残る。round-3 で追加した install-boundary mutation evidence と RT no-alloc mutation evidence も引き続き有効であり、round-4 はそれらの contract を狭めずに ordering solver と vault API surface だけを修正した。

## 5. NotRun / 対象外

| 検証 | 状態 | 理由 |
| --- | --- | --- |
| `check-full` / `lint-full` / `test-full` / `verify-full`、Feature Matrix、MSRV、3OS 横断 | **NotRun** | `POLICIES.md` §5 に従い、変更範囲比例のローカル laneを実施。全体回帰は Daily Full CI / 手動 Full CI に委譲 |
| AudioLens / Synvelis consumer lane | **NotRun** | Issue #1319 は consumer test 更新と rev pin bumpを対象外とし、worker boundary も ruviform 内に限定。public contract 変更を RF 内契約テストで検証した |
| `ruviform-media-core` の個別 `check` / `lint` / `test` | **NotRun** | 同 crate の実装・`Cargo.lock` は未変更。`source_sequence` contract の意味論変更もない。bridge/core 側 compile と `test-rt` の workspace 実行で integration を確認した |
| real OS MIDI device manual opt-in test (`real_midi_device_drives_input_tx_to_stage`) | **NotRun** | OS MIDI input device を要求する manual opt-in test。`midi_wiring` では従来どおり 1 ignored として報告される |
| OS MIDI backend、実 MIDI device、VST3/CLAP ABI、GUI | **NotRun** | Issue #1319 の対象外。wire ABI、OS backend、GUI は変更していない |

設計契約の正本は [../../docs/designs/rf1319-transport-midi-state-reconstruction.md](../../docs/designs/rf1319-transport-midi-state-reconstruction.md)、`transport_bridge.rs` の `chase_span_events` API 文書、`event.rs` の merge ordering 文書、`control.rs` / `vault.rs` の generation identity・retry 文書。
