# evidence/rf1319 — transport discontinuity MIDI state reconstruction 検証記録

Issue #1319、PR #1322 round-3 re-review で指摘された ordering / generation contract defect に対するローカル検証の記録。対象 worktree は `G:\orca\workspaces\ruviform\rf1319-midi-chase`、OS は Windows。round-3 base は `origin/main` `9cf5c37be75472a805488f0975b0a30fd5095b47`、round-3 開始時 head は `c79cbdc5991741a2942557912ec7b086413b3743`。

round-3 validation implementation head は `b5365b0cc48d1a544b094dd57a38815aec56169a` である。この commit に round-3 の code、regression test、設計契約が入る。最終 PR head SHA は PR 本文と worker_done に 40 hex で記録する。Git commit object の hash には tree を経由してファイル内容自体が入るため、ある commit が自分自身の SHA をその commit 内のファイルへ含めることはできない。このため本ファイルには validation 対象の implementation head を記録する。この evidence metadata を追加する commit が最終 PR head になっても、implementation head との差分は `evidence/rf1319/` の記録だけである。

## 1. round-3 正規検証 lane

| 検証 | コマンド | exit | 結果 |
| --- | --- | ---: | --- |
| フォーマット | `mise run fmt-check` | 0 | **Pass** |
| plugin-core 型チェック | `mise run check ruviform-plugin-core` | 0 | **Pass** |
| plugin-core lint (`-D warnings`) | `mise run lint ruviform-plugin-core` | 0 | **Pass** |
| plugin-core テスト | `mise run test ruviform-plugin-core` | 0 | **Pass** — lib 238 passed、integration 4/11/14/8 passed、doctest 37 passed、compile-fail doctest 2 passed を含む計 314 passed |
| bridge 型チェック | `mise run check ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge lint (`-D warnings`) | `mise run lint ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge テスト | `mise run test ruviform-audio-plugin-bridge` | 0 | **Pass** — 計 183 passed / 1 ignored。`midi_wiring` は 33 passed / 1 ignored、`scheduled_control` は 10 passed |
| RT contract lane | `mise run test-rt` | 0 | **Pass** — workspace `rt_` filter で計 400 passed。`rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc`、`rt_scheduled_group_drain_stage_apply_report_no_alloc` を含む |

生ログ: [round3-fmt-check.txt](./round3-fmt-check.txt)、[round3-check-plugin-core.txt](./round3-check-plugin-core.txt)、[round3-lint-plugin-core.txt](./round3-lint-plugin-core.txt)、[round3-test-plugin-core.txt](./round3-test-plugin-core.txt)、[round3-check-audio-plugin-bridge.txt](./round3-check-audio-plugin-bridge.txt)、[round3-lint-audio-plugin-bridge.txt](./round3-lint-audio-plugin-bridge.txt)、[round3-test-audio-plugin-bridge.txt](./round3-test-audio-plugin-bridge.txt)、[round3-test-rt.txt](./round3-test-rt.txt)。exit 集約は [round3-lane-status.txt](./round3-lane-status.txt)。

## 2. round-3 blocker / major の採用契約と decisive evidence

| finding | 採用契約 / 修正 | decisive test / evidence | 結果 |
| --- | --- | --- | --- |
| Blocker 1. key-insensitive frontier が chased survivor を殺す | ordering を constraint として分離する。same-source authored order は unrelated key を含めて hard causal constraint とし、cross-source off-before-chase-on は generated chase/release 側の移動で満たす。key 非依存の global frontier は置かない。bridge の実 generated stream は eviction/release が off-only、chase note が on-only なので、exact dead-pair を含む discontinuity case は authored order を崩さずに jointly satisfiableである | core `merge_generated_two_key_exact_offs_reach_their_chase_ons`、bridge `seek_two_key_exact_offs_preserve_both_chased_survivors` | **Pass** — core では plan `[Off64, Off60]` の authored orderを保ち、両 exact Off が対応する chase On より前に来る。bridge では key 60/64 の survivor が両方残り、後続 Stop が両 key を releaseする。collapse report は 0 で wire と一致する |
| Major 2. unrelated authored event を跨ぐと normal playback causality が壊れる | authored event は移動自由度にしない。generated chase は exact Off の後ろへ移動し、authored exact plan/live 内の順序は跨がない。legacy all-authored merge でも same-source unrelated order を跨がない | core `merge_normal_playback_preserves_unrelated_authored_live_order`、`merge_generated_chase_moves_after_exact_off_without_crossing_plan_order`、bridge `seek_exact_position_off_after_unrelated_key_preserves_chased_survivor` | **Pass** — normal playback の live authored order `On64 → Off60` は provenance `[0, 1, 1]` で保持される。generated case では authored `On64 → Off60` を保ったまま chase On60 が exact Off60 の後ろへ移動する |
| dead-pair retrigger の satisfiability | exact-position `On → Off` は authored dead pair として先に適用し、whole-prefix で残る pre-position note の generated chase はその後ろへ置く。authored pair を反転しない | core `merge_generated_chase_after_authored_dead_pair_is_satisfiable`、bridge `seek_exact_position_dead_note_preserves_sustained_note` | **Pass** — wire は release、exact On、exact Off、chase On。Stop は survivor を releaseする |
| mixed exact-position accounting | exact-position attack は通常 window の authored eventなので chase は複写せず、collapse accounting からも除外する。一方、active exact subsequence に置き換えられた pre-position survivor は defined loss として数える | bridge `seek_pre_position_survivor_collapse_counts_with_two_exact_position_ons` | **Pass** — pre-position On 1 件と exact-position On 2 件の入力で、wire は release + exact On 2 件（chase 由来の 3 件目なし）、`collapsed == 1` を reportする |
| ordering red-before evidence | round-3 修正前の frontier/authored-crossing 実装で decisive test を実行 | [round3-ordering-before-fix.txt](./round3-ordering-before-fix.txt) | **Fail（検出成功）** — normal authored order test は `[1,0,1]` vs `[0,1,1]`、single-key generated test は `[0,2,1,2]` vs `[0,2,2,1]`、two-key test は `plan_off60 < chase_on60` assertion failure |
| ordering green-after evidence | 最終 tree で focused test を再実行 | [round3-ordering-after-fix.txt](./round3-ordering-after-fix.txt) | **Pass** — core 6 件、bridge 4 件の focused test がすべて exit 0 |

`merge_authored_two_key_offs_reach_their_cross_source_ons` は、legacy all-authored merge でも独立 key の解決が互いを阻害しないことを確認する。`source_sequence` の media-core contract は変更していない。same-source authored order が causal ordering key であるという既存意味論を、merge 側が侵さない形に合わせたためである。

## 3. generation / vault contract gap

| gap | 採用契約 / 修正 | evidence | 結果 |
| --- | --- | --- | --- |
| `install_plan_stamped` の generation identity 欠落 | stamped API の rustdoc に vault-global generation identity と retry semantics を追加した。stamp namespace は vault より厳しく、同一 `Arc` の re-stamp でも `ParamStampConflict` とすることを intentional contract として明記した | rustdoc と `docs/designs/rf1319-transport-midi-state-reconstruction.md` | **Pass** — bridge check/lint/test pass |
| public `PlanVault` の correct external use | `PlanVaultInstallRejection` と `PlanVault::install_checked` を public API として追加し、capacity full と generation conflict を区別できるようにした。legacy boolean `install` も conflict を fail-closed で拒否する | unit `plan_vault_install_checked_distinguishes_generation_conflict_from_full`、bridge `retained_generation_reuse_by_different_plan_is_rejected` | **Pass** — same-`Arc` reuse は idempotent、different-`Arc` same-generation は typed conflict、capacity full は別 typed rejection |
| scheduler staging failure 後の retry semantics | direct install は vault clone を scheduler staging より先に行い、staging failure で hold-forever vault を rollback しないことを明記した。retry は同一 `Arc` または新しい generation に限る。scheduled group は core staging validation を vault/stamp commit より前に行うため、accepted 前 rejection では retry できる | `install_plan` / `install_plan_stamped` rustdoc、rf1319 design memo | **Pass** — bridge check/lint/test pass |
| install-boundary interaction | span context の generation を vault から引く規則を維持し、install 直後 span が valid new-generation prefixを chase する。retired generation fail-closed は変更しない | `mid_callback_install_chases_valid_new_generation_plan`、`mid_callback_install_duplicate_pitch_normalizes_and_reports` | **Pass** — post-install span は release、Pitch Bend、CC、Note On の順で new-generation chaseを配送し、duplicate normalization は `collapsed == 1` を reportする |

## 4. mutation evidence

round-3 で要求された blocker 3 と install-boundary interaction について、実装を一時的に壊して test が検出することを確認し、byte-identical に revertしてから green を再確認した。

| mutation | 対象 test | 結果 |
| --- | --- | --- |
| `PlanVault::install_checked` の generation-conflict precheck を無効化 | `retained_generation_reuse_by_different_plan_is_rejected` | **Fail（検出成功）** — conflicting generation-1 plan が activateし、wire は `[(0, On60), (0, On64)]`、期待する reject 時の空 wire と不一致。exit 101。ログ: [round3-blocker3-generation-mutation-red.txt](./round3-blocker3-generation-mutation-red.txt) |
| 上記 mutation を byte-identical revert | 同じ test | **Pass** — exit 0。ログ: [round3-blocker3-generation-after-revert-green.txt](./round3-blocker3-generation-after-revert-green.txt) |
| install-boundary chase lookup を span generation ではなく generation+1 へ変更 | `mid_callback_install_chases_valid_new_generation_plan` | **Fail（検出成功）** — wire は release Off60 だけになり、valid generation-2 の Pitch Bend/CC/Note On chase が欠落。exit 101。ログ: [round3-install-boundary-mutation-red.txt](./round3-install-boundary-mutation-red.txt) |
| 上記 mutation を byte-identical revert | install-boundary chase test と duplicate interaction test | **Pass** — 両 test exit 0。ログ: [round3-install-boundary-after-revert-green.txt](./round3-install-boundary-after-revert-green.txt) |

RT no-alloc の mutation 検出能力は round-1 で証明済みであり、対象行を byte-identical に戻した後の green も保存されている。対象 test の targeted mutation は allocation failure で abortし、revert 後は passする。ログ: [rt-noalloc-targeted-mutation.txt](./rt-noalloc-targeted-mutation.txt)、[rt-noalloc-targeted-after-revert.txt](./rt-noalloc-targeted-after-revert.txt)、[test-rt-mutation.txt](./test-rt-mutation.txt)、[test-rt-after-revert.txt](./test-rt-after-revert.txt)。round-3 最終 laneでも `mise run test-rt` は 400 passed であり、新しい merge ordering passと vault scanは固定長 scratch/table 上の bounded copy/scanで、RT allocation を追加しない。

## 5. round-1 / round-2 contract の保持

| 既存 contract | round-3 状態 |
| --- | --- |
| exact-position duplicate accounting（suppression 前に計上） | 維持。`seek_exact_position_duplicate_is_accounted` を含む `midi_wiring` 33 passed |
| ordering-aware exact subsequence（dead pair で sustained note を落とさない） | 維持し、ordering の自由度を generated chase 側へ明確化 |
| install-boundary で valid new-generation plan を chase | 維持。mutation red/green を追加 |
| retired generation fail-closed | 維持。generation一致 eventだけを scanし、vaultになければ chaseは空 |
| generation reuse は同一 `Arc` のみ valid | 維持し、public checked install APIと retry docsを追加 |
| exact-position attacks は ordinary authored plan events | 維持。複数 exact Onを collapse accountingへ誤計上しない |
| CC/Pitch Bend bounded backward scan | 変更なし。canonical bridge/core tests pass |
| capacity/budget overflow reporting | 変更なし。`ChaseOverflow` / `ChaseDuplicatePitchCollapsed` 分離を維持 |
| RT bounded/no-alloc | 維持。`test-rt` 400 passed |

round-2 の canonical evidenceは [round2-test-plugin-core.txt](./round2-test-plugin-core.txt)、[round2-test-audio-plugin-bridge.txt](./round2-test-audio-plugin-bridge.txt)、[round2-test-rt.txt](./round2-test-rt.txt) に残る。round-3 の変更は、その上に ordering provenanceと generation/vault contract を追加したものである。

## 6. NotRun / 対象外

| 検証 | 状態 | 理由 |
| --- | --- | --- |
| `check-full` / `lint-full` / `test-full` / `verify-full`、Feature Matrix、MSRV、3OS 横断 | **NotRun** | `POLICIES.md` §5 に従い、変更範囲比例のローカル laneを実施。全体回帰は Daily Full CI / 手動 Full CI に委譲 |
| AudioLens / Synvelis consumer lane | **NotRun** | Issue #1319 は consumer test 更新と rev pin bumpを対象外とし、worker boundary も ruviform 内に限定。additive な API / 契約拡張を RF 内契約テストで検証した |
| `ruviform-media-core` の個別 `check` / `lint` / `test` | **NotRun** | 同 crate の実装・`Cargo.lock` は未変更。`source_sequence` contract の意味論変更もない。bridge/core 側 compile と `test-rt` の workspace 実行で integration を確認した |
| real OS MIDI device manual opt-in test (`real_midi_device_drives_input_tx_to_stage`) | **NotRun** | OS MIDI input device を要求する manual opt-in test。`midi_wiring` では従来どおり 1 ignored として報告される |
| OS MIDI backend、実 MIDI device、VST3/CLAP ABI、GUI | **NotRun** | Issue #1319 の対象外。wire ABI、OS backend、GUI は変更していない |

設計契約の正本は [../../docs/designs/rf1319-transport-midi-state-reconstruction.md](../../docs/designs/rf1319-transport-midi-state-reconstruction.md)、`transport_bridge.rs` の `chase_span_events` API 文書、`event.rs` の merge ordering 文書、`control.rs` / `vault.rs` の generation identity・retry文書。
