# evidence/rf1319 — transport discontinuity MIDI state reconstruction 検証記録

Issue #1319、PR #1322 round-5 re-review で指摘された merge ordering solver の deadline cost、cross-source parameter precedence、solver metadata 格納先、cycle regression / observability gap に対するローカル検証の記録。対象 worktree は `G:\orca\workspaces\ruviform\rf1319-midi-chase`、OS は Windows。round-5 開始時 head は `578cbfaf5c70911f1e626effd1bfed9b30916704`。

round-5 validation implementation head は `59d2d93e2792e52f1191092597e62c82e93f31e7` である。この commit に round-5 の code、regression test、設計契約が入る。Git commit object の hash には tree を経由してファイル内容自体が入るため、ある commit が自分自身の SHA をその commit 内のファイルへ含めることはできない。このため本ファイルには validation 対象の implementation head を記録する。この evidence metadata を追加する commit が最終 PR head になっても、implementation head との差分は `evidence/rf1319/` の記録だけである。

## 1. round-5 正規検証 lane

| 検証 | コマンド | exit | 結果 |
| --- | --- | ---: | --- |
| フォーマット | `mise run fmt-check` | 0 | **Pass** |
| plugin-core 型チェック | `mise run check ruviform-plugin-core` | 0 | **Pass** |
| plugin-core lint (`-D warnings`) | `mise run lint ruviform-plugin-core` | 0 | **Pass** |
| plugin-core テスト | `mise run test ruviform-plugin-core` | 0 | **Pass** — 計 325 passed / 1 ignored。lib 249 passed / 1 ignored、integration 37 passed、doctest 37 passed、compile-fail doctest 2 passed |
| bridge 型チェック | `mise run check ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge lint (`-D warnings`) | `mise run lint ruviform-audio-plugin-bridge` | 0 | **Pass** |
| bridge テスト | `mise run test ruviform-audio-plugin-bridge` | 0 | **Pass** — 計 185 passed / 1 ignored。`midi_wiring` は 35 passed / 1 ignored、`scheduled_control` は 10 passed |
| RT contract lane | `mise run test-rt` | 0 | **Pass** — workspace `rt_` filter で計 402 passed。`rt_merge_constraint_solver_no_alloc`、`rt_merge_call_events_no_alloc`、`rt_chase_span_events_no_alloc`、`rt_midi_wiring_no_alloc`、`rt_install_boundary_chase_no_alloc` を含む |

生ログ: [round5-fmt-check.txt](./round5-fmt-check.txt)、[round5-check-plugin-core.txt](./round5-check-plugin-core.txt)、[round5-lint-plugin-core.txt](./round5-lint-plugin-core.txt)、[round5-test-plugin-core.txt](./round5-test-plugin-core.txt)、[round5-check-audio-plugin-bridge.txt](./round5-check-audio-plugin-bridge.txt)、[round5-lint-audio-plugin-bridge.txt](./round5-lint-audio-plugin-bridge.txt)、[round5-test-audio-plugin-bridge.txt](./round5-test-audio-plugin-bridge.txt)、[round5-test-rt.txt](./round5-test-rt.txt)。exit 集約は [round5-lane-status.txt](./round5-lane-status.txt)。

## 2. round-5 Blocker 1 — deadline bound を持つ sparse solver

merge ordering は dense な all-pairs scan をやめ、explicit scratch 上の sparse constraint solver へ移した。constraint construction は same-source chain、note identity/source grouping、control target grouping だけを使う。fail-safe successor は cross-source same-identity Note On list から辿るので、unrelated event pair を dense に走査しない。solver run size は `MAX_SOLVED_SAME_OFFSET_RUN = 512` で hard bound である。

generated event と cross-source off/on collision candidate のどちらもない same-offset run は stable input order が全 constraint を既に満たすため、solverへ入らず線形 scan のまま通す。oversize run でもこの fast-path scan は positional touched list を使わず、direct MIDI key table の entry を第 2 pass で reset する。`merge_oversized_fast_path_scans_distinct_note_identities` は solver cap を超える 514 件の distinct note identity を持つ collision-free run が ordering overflow なしで通ることを確認する。

上限を超えた constrained run は event を落とさず stable input order で配送し、その run の全 event 数を `MergeOutcome::ordering_overflow` に計上する。これは fail-safe 求解だけを諦める typed degradation であり、silent loss ではない。bridge はこの count を `NodeStatusSnapshot::event_merge_ordering_overflow` へ写し、event scratch overflow incident とは混ぜない。`sacrificed` fail-safe edge 数も `MergeOutcome::fail_safe_sacrificed` と `NodeStatusSnapshot::event_merge_fail_safe_sacrificed` に出る。

bridge 側の linear input budget も clamp した。`max_events_per_span > MAX_NODE_EVENTS_PER_SPAN (1024)` は `AttachError::BudgetConfig` で reject され、任意の `u32` budget が RT merge path へ入らない。fixed ledger/chase/chunk bound と合わせた node merge union の上限は 6,688 events である。

### callback budget に対する timing evidence

manual ignored probe `merge_solver_deadline_timing_probe` を release mode で 3 回実行した。48 kHz の callback budget は 128 frames で 2,666.7 µs、512 frames で 10,666.7 µsである。表の percent は各 run の平均値ではなく、3 回中の worst average microsecond を budget へ直接比較したものである。

| shape | events | 3 回の avg µs | worst avg | worst / 128-frame budget | worst / 512-frame budget |
| --- | ---: | --- | ---: | ---: | ---: |
| dense alternating same-key solver bound | 512 | 127.2 / 110.0 / 103.4 | 127.2 µs | 4.8% | 1.2% |
| large same-offset normal-playback fast path | 4,096 | 54.7 / 36.6 / 32.1 | 54.7 µs | 2.1% | 0.5% |
| maximum node union, distributed offsets | 6,688 | 105.6 / 58.4 / 58.3 | 105.6 µs | 4.0% | 1.0% |

ログ: [round5-ordering-timing.txt](./round5-ordering-timing.txt)。この値は shared Windows host 上の wall-clock evidence であり、plugin DSP を含む end-to-end deadline 適合の証明ではない。ただし round-4 の millisecond-scale dense solve と違い、merge pass 自体の measured worst は小さい 128-frame budget に対しても 5% 未満であり、512 events を超える constrained same-offset run は typed stable-order degradation へ切り替わる。RT allocation contract は別途 `rt_merge_constraint_solver_no_alloc` と `mise run test-rt` が passしている。ordering scratch は activation-time allocation 用の固定 49,664 `u16` words（99,328 bytes）であり、RT closure 内で確保しない。

## 3. round-5 Blocker 2 — same-target parameter/control precedence

plan `[On60, ParamX=0]`、chunk `[ParamX=1]`、live `[Off60]` の round-5 counterexample を `merge_same_target_parameter_precedence_survives_note_constraints` として追加した。expected provenance は `[live Off, plan On, plan Param, chunk Param]` であり、wire last-wins は chunk value を残す。parameter/control precedence は heuristic tie-break ではなく explicit hard constraint である。同じ target の events は source 内 chain と adjacent source boundary chain で順序づけ、note reordering が chunk-over-plan / live-last precedence を反転しないようにする。

| coverage | test / evidence | 結果 |
| --- | --- | --- |
| exact plan/chunk/live counterexample | `merge_same_target_parameter_precedence_survives_note_constraints` | **Pass** — param source order `[plan, chunk]`、`fail_safe_sacrificed = 0` |
| precedence constraint を外す mutation | [round5-precedence-mutation-red.txt](./round5-precedence-mutation-red.txt) | **Fail（検出成功）** — `build_control_precedence_edges` 呼び出しを除去すると provenance が `[1, 2, 0, 0]` へ変わり、期待 `[2, 0, 0, 1]` と不一致。exit 101 |
| byte-identical revert 後の focused solver suite | [round5-focused-green.txt](./round5-focused-green.txt)、[round5-precedence-mutation-revert.txt](./round5-precedence-mutation-revert.txt) | **Pass** — merge-focused 29 passed / 1 ignored。precedence、all-authored cycle、overflow、fast-path、RT no-alloc を含む |

## 4. Required 3/4 — explicit scratch、all-authored cycle、observability

solver metadata は `Event::reserved` に置かない。`merge_call_events` / `merge_call_events_with_generated_sources` は caller-provided `order_scratch` を要求し、不足は `MergeError::OrderScratchTooSmall` の typed rejection である。scratch は output position index の side array、fixed MIDI key table、group table、edge chain storageだけを持ち、wire-visible event payloadを solver provenance に使わない。

| coverage | test | 結果 |
| --- | --- | --- |
| undersized explicit scratch | `merge_call_events_rejects_undersized_order_scratch` | **Pass** — `required` / `supplied` を持つ typed rejection |
| all-authored plan/live dead-pair cycle | `merge_unsatisfiable_all_authored_cycle_uses_stable_fallback_and_reports` | **Pass** — generated source がなくても両方向 fail-safe cycle を検出し、hard authored causality を保った stable fallbackで `fail_safe_sacrificed = 1` |
| oversized constrained run | `merge_oversized_constrained_run_overflows_to_stable_order` | **Pass** — 全 event を配送し、stable input order のまま `ordering_overflow = run len` |
| collision-free oversized fast path | `merge_same_offset_fast_path_is_untouched_beyond_solver_bound`、`merge_oversized_fast_path_scans_distinct_note_identities` | **Pass** — `ordering_overflow = 0`、event loss なし |
| bridge budget clamp | `attach_rejects_span_event_budget_above_rt_bound` | **Pass** — `MAX_NODE_EVENTS_PER_SPAN + 1` が `AttachError::BudgetConfig` |
| solver no-alloc | `rt_merge_constraint_solver_no_alloc` | **Pass** — scratch は closure 外で preallocateし、generated/authored constraint solve 内で allocation なし |

round-4 の satisfiable counterexample、generated/authored cycle、3-key interleaving、cross-key chain、bridge exact `Off → On` retrigger regression は contract を変えずに残してあり、round-5 canonical laneで passする。

## 5. round-1 〜 round-4 contract の保持

| 既存 contract | round-5 状態 |
| --- | --- |
| exact-position duplicate accounting（suppression 前に計上） | 維持。canonical bridge tests pass |
| ordering-aware exact subsequence（dead pair で sustained note を落とさない） | 維持。canonical bridge tests pass |
| install-boundary で valid new-generation plan を chase | 維持。canonical bridge tests pass |
| retired generation fail-closed | 維持。generation 一致 event だけを scanし、vault に該当 generation がなければ chase は空 |
| generation reuse は同一 `Arc` のみ valid | 維持。vault-global checked install が唯一の direct vault install API |
| exact-position attacks は ordinary authored plan events | 維持。複数 exact On を collapse accounting へ誤計上しない |
| round-4 deterministic hard-cycle fallback | 維持。fallback が犠牲にするのは blocking fail-safe edgeだけで、hard causality は反転しない |
| CC/Pitch Bend bounded backward scan | 変更なし。canonical bridge/core tests pass |
| capacity/budget overflow reporting | 変更なし。`ChaseOverflow` / `ChaseDuplicatePitchCollapsed` 分離を維持 |
| `ScheduledEvent::source_sequence` semantics | 変更なし。same-source authored order が causal ordering key である既存意味論を merge 側が侵さない |

round-4 までの canonical/mutation evidence は [round4-test-plugin-core.txt](./round4-test-plugin-core.txt)、[round4-test-audio-plugin-bridge.txt](./round4-test-audio-plugin-bridge.txt)、[round4-test-rt.txt](./round4-test-rt.txt)、[round4-failsafe-mutation-red.txt](./round4-failsafe-mutation-red.txt)、round-3/round-1 の各 logに残る。round-5 はそれらの contract を狭めず、ordering solver の cost model、precedence constraint、scratch ownership、hard-bound observabilityを修正した。

## 6. NotRun / 対象外

| 検証 | 状態 | 理由 |
| --- | --- | --- |
| `check-full` / `lint-full` / `test-full` / `verify-full`、Feature Matrix、MSRV、3OS 横断 | **NotRun** | `POLICIES.md` §5 に従い、変更範囲比例のローカル laneを実施。全体回帰は Daily Full CI / 手動 Full CI に委譲 |
| AudioLens / Synvelis consumer lane | **NotRun** | Issue #1319 は consumer test 更新と rev pin bumpを対象外とし、worker boundary も ruviform 内に限定。public contract 変更を RF 内契約テストで検証した |
| `ruviform-media-core` の個別 `check` / `lint` / `test` | **NotRun** | 同 crate の実装・`Cargo.lock` は未変更。`source_sequence` contract の意味論変更もない。bridge/core 側 compile と `test-rt` の workspace 実行で integration を確認した |
| real OS MIDI device manual opt-in test (`real_midi_device_drives_input_tx_to_stage`) | **NotRun** | OS MIDI input device を要求する manual opt-in test。`midi_wiring` では従来どおり 1 ignored として報告される |
| OS MIDI backend、実 MIDI device、VST3/CLAP ABI、GUI | **NotRun** | Issue #1319 の対象外。wire ABI、OS backend、GUI は変更していない |

設計契約の正本は [../../docs/designs/rf1319-transport-midi-state-reconstruction.md](../../docs/designs/rf1319-transport-midi-state-reconstruction.md)、`transport_bridge.rs` の `chase_span_events` API 文書、`event.rs` / `merge_order.rs` の merge ordering 文書、`control.rs` / `vault.rs` の generation identity・retry 文書。
