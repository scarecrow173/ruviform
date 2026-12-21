# 検証レーン棚卸し — 未接続タスクと `#[ignore]` 試験の分類

この文書は、CI への接続状態を持たない mise タスクと `#[ignore]` でゲートされた試験の全件を、実装・設計意図・間接呼出と照合して分類し、各件の対応方針と手動実行入口を示す運用文書である。分類ルールは §1 の (A) CI 接続 / (B) 手動明記 / (C) 退役に従う。CI への追加接続と退役はこの文書では実施せず、§6 に別 PR 用の具体案として示す。

件数はソース上の属性単位で、複数ターゲットに取り込む共有試験も 1 件とする。接続は静的な選択経路を示し、過去の実行有無や成功を保証しない。

調査時点の HEAD は `f1533ac6`（2026-12-21）。調査は現行コードを正本とし、Phase 2 調査時点（`737d3456`）からの差分も織り込んである。

## 1. 分類ルールと用語

- **(A) CI 接続**: workflow のゲートに接続し、自動実行する。接続にはコスト（実行時間）と決定性の根拠が要る。
- **(B) 手動明記**: 手動実行の入口と前提条件を運用文書に明記し、任意実行のレーンとして維持する。
- **(C) 退役**: 実験終了・重複・陳腐化を根拠に削除する。退役には所有者確認が要るため、この文書では確定させず「退役検討」として提案に留める。

試験の実行経路は次の語で区別する。**CI 接続済み**は PR/Full CI のゲートで自動実行されるもの、**レーン接続済み（手動）**は `#[ignore]` を明示選択する手動 mise レーンが存在するもの、**workflow 直結（M）**は手動トリガー workflow（`virtual-audio-driver-probe.yml`）のステージが直接起動するもの、**間接呼出**は非 ignore の親試験が子プロセスとして `--exact --ignored` 指定で起動するものである。

## 2. ignore 試験 240 件の集計

現 HEAD の属性位置にある `#[ignore]` は 240 件（Phase 2 調査の 240 件と一致）。実行経路との照合結果は次のとおりである。

| 実行経路 | 件数 | 扱い |
| --- | --- | --- |
| CI 接続済み（`test-l1-real-plugin`） | 148 | 追加対応不要 |
| レーン接続済み（手動 / 手動+M） | 34 | 入口は §5 |
| workflow 直結（M: virtual-audio-driver-probe） | 2 | 入口は §5 |
| 間接呼出（CI 経由） | 1 | 追加対応不要 |
| **未接続** | **55** | §3 で全件分類 |

未接続と判定するまでに、次の三種の落とし穴を個別に排除した。

1. lane が選択する試験ターゲットの中にあっても、`c3-fixture` / `c5-fixture` / `windows-midi-services` / `gpui-offscreen-test` の feature ゲートでコンパイル自体が除外される試験は、lane の feature 指定にそれらが含まれない限り実行されない。`test-l1-real-plugin` の fixture 試験は `l1-runner` のみを指定するため、`c5_editor_state_live_l1` など lane 対象ファイル内の feature ゲート試験は この選択ではコンパイルされない。
2. `#[path]` インクルードや子プロセス再実行で、ファイルの置き場所と実行経路が一致しないものがある。`tools/plugin-fixtures/owner_sta_case.rs` は `l1_real_test_plugin_e2e.rs` に取り込まれるが feature ゲートで除外される。逆に `child_create_new_once` は ignore だが、CI で動く親試験 `create_new_contention_multi_process` が子プロセスを `--exact --ignored` 指定で起動するため、親経由の CI 経路がある。
3. wasapi 系プローブ 2 件は mise レーンを持たないが、`virtual-audio-driver-probe.yml` の専用ステージが PowerShell コントローラ経由で直接起動する。workflow 直結として接続済みと判定した。

## 3. 未接続 ignore 試験 55 件の全件分類

分類の根拠は、ignore 理由文・ファイルヘッダの設計記述・実行に必要なリソースの三つを照合した結果である。「CI 接続候補」は (A) の対象として §6 で提案するもの、「手動明記」は (B) 確定で入口を §5 に示すものである。退役 (C) に確定できるものはなかった（後述）。

#### `crates/ruviform-io-e2e/tests/large_staged.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 440 | `large_staged_4gib_boundary` | 手動明記 | manual-large-staged | opt-in real-4GiB boundary lane — run `mise run test ruviform-io-e2e --test large_staged -- --ignored --nocaptu… |

#### `crates/ruviform-io-file/tests/os_publish.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 562 | `held_parent_bounds_readback_strict_publish_and_abort` | CI接続候補 | os-publish-held-parent | requires Linux descriptor-link support and an admitted filesystem in TMPDIR |
| 620 | `paired_parent_keeps_read_authority_over_the_published_bytes` | CI接続候補 | os-publish-held-parent | requires Linux descriptor-link support and an admitted filesystem in TMPDIR |
| 670 | `approved_nested_child_uses_one_held_object_for_read_and_publish` | CI接続候補 | os-publish-held-parent | requires Linux openat2, descriptor-link support and an admitted filesystem in TMPDIR |
| 728 | `held_read_parent_checks_the_selected_child_without_opening_a_leaf` | CI接続候補 | os-publish-held-parent | requires Linux openat2 and an admitted filesystem in TMPDIR |
| 754 | `approved_child_refuses_wrong_root_and_invalid_existing_components` | CI接続候補 | os-publish-held-parent | requires Linux openat2 and an admitted filesystem in TMPDIR |
| 807 | `held_parent_follows_the_selected_directory_object` | CI接続候補 | os-publish-held-parent | requires Linux descriptor-link support and an admitted filesystem in TMPDIR |
| 850 | `held_parent_preserves_sentinel_and_admits_one_contender` | CI接続候補 | os-publish-held-parent | requires Linux descriptor-link support and an admitted filesystem in TMPDIR |

#### `crates/ruviform-midi-device/tests/loopback/wms.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 107 | `qualified_ump_adapter` | 手動明記 | manual-wms | RVF_WMS_DIAGNOSTICS=1 and isolated Microsoft diagnostics pair |

#### `crates/ruviform-plugin-core/src/event.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 2024 | `merge_solver_deadline_timing_probe` | 手動明記 | manual-probe | manual worst-case timing evidence probe |

#### `crates/ruviform-plugin-dock-test/src/c2_poc/bench.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 205 | `real_closed_endpoint_control` | 手動明記 | manual-poc-c2 | 60 s wall-clock non-RT control; build the dedicated test VST3 L1 runner and cdylib first |

#### `crates/ruviform-plugin-dock-test/src/c2_poc/mod.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 3587 | `foreign_controls_do_not_quit_the_shared_pump` | 手動明記 | manual-poc-c2 | Windows desktop; creates two hidden controls |
| 3611 | `two_docks_recreate_one_and_keep_the_other_pumping` | 手動明記 | manual-gui-l2 | interactive Windows desktop, two visible non-overlapping windows |

#### `crates/ruviform-plugin-export/src/gui.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 1652 | `input_owner_is_hidden_unowned_and_nonactivating` | 手動明記 | manual-gui-l2 | requires an interactive Windows desktop |
| 1700 | `floating_container_is_unowned` | 手動明記 | manual-gui-l2 | requires an interactive Windows desktop |

#### `crates/ruviform-plugin-export/src/gui/webview2_probe_tests.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 243 | `webview2_environment_completion_observes_sta_owner_thread` | 手動明記 | manual-webview2-probe | real external WebView2 runtime compatibility probe |

#### `crates/ruviform-plugin-export/tests/l1_runner_e2e.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 2566 | `e2e_owner_affinity_vst3_editor_real_abi` | CI接続候補 | l1-realabi-editor | requires the workspace-built VST3 fixture cdylib and l1-runner |
| 2579 | `e2e_owner_affinity_clap_editor_real_abi` | CI接続候補 | l1-realabi-editor | requires the workspace-built CLAP fixture cdylib and l1-runner |
| 2688 | `e2e_webview2_clap_editor_real_floating_real_abi` | 手動明記 | manual-webview2-gui | requires the workspace-built CLAP fixture cdylib, l1-runner, and WebView2 runtime |
| 2820 | `e2e_webview2_clap_editor_real_floating_failure_detected` | 手動明記 | manual-webview2-gui | requires the workspace-built CLAP fixture cdylib, l1-runner, and WebView2 runtime |
| 2995 | `e2e_owner_affinity_clap_stateful_callback_real_abi` | CI接続候補 | l1-realabi-editor | requires the workspace-built CLAP fixture cdylib and l1-runner |
| 4120 | `e2e_vst3_popup_owner_topology_rf1727` | CI接続候補 | l1-realabi-editor | requires the workspace-built VST3 fixture cdylib and l1-runner |
| 4135 | `e2e_clap_popup_owner_topology_rf1727` | CI接続候補 | l1-realabi-editor | requires the workspace-built CLAP fixture cdylib and l1-runner |
| 4153 | `e2e_floating_foreign_owner_input_queue_contrast` | 手動明記 | manual-gui-l2 | requires an interactive Windows desktop |

#### `crates/ruviform-plugin-host/tests/l1_scale_probe.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 199 | `probe_scale_idle` | 手動明記 | manual-probe | manual Issue #120 measurement — run explicitly |
| 260 | `probe_crash_latency` | 手動明記 | manual-probe | manual Issue #120 measurement — run explicitly |
| 328 | `probe_recv_timeout_cadence` | 手動明記 | manual-probe | manual Issue #120 measurement — run explicitly |
| 356 | `probe_command_rtt` | 手動明記 | manual-probe | manual Issue #120 measurement — run explicitly |
| 395 | `probe_bundled_block_rate` | 手動明記 | manual-probe | manual Issue #120 measurement — run explicitly |
| 478 | `probe_block_rate` | 手動明記 | manual-probe | manual Issue #120 measurement — run explicitly |

#### `crates/ruviform-plugin-host/tests/l1_supervisor_real_abi_e2e.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 451 | `real_abi_gui_less_audio_hang_recovers_vst3_and_clap` | CI接続候補 | l1-realabi-supervisor | requires workspace-built VST3/CLAP l1-runner fixtures; run after `cargo build -p ruviform-plugin-test-vst3 -p… |
| 461 | `real_abi_gui_less_process_death_recovers_without_hang_attribution` | CI接続候補 | l1-realabi-supervisor | requires workspace-built VST3/CLAP l1-runner fixtures; run after `cargo build -p ruviform-plugin-test-vst3 -p… |
| 646 | `real_abi_floating_ui_hang_recovers_with_confirmed_forced_kill_vst3_and_clap` | CI接続候補 | l1-realabi-supervisor-hiddenwin | creates hidden real Floating windows; requires workspace-built state-capable fixtures and RVF_TEST_EDITOR_HANG… |
| 657 | `real_abi_floating_close_recreate_keeps_channels_healthy_vst3_and_clap` | CI接続候補 | l1-realabi-supervisor-hiddenwin | creates hidden real Floating windows; requires workspace-built VST3/CLAP l1-runner fixtures |

#### `crates/ruviform-plugin-test-clap/src/editor.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 2561 | `set_parent_creates_real_child_hwnd` | 手動明記 | manual-hwnd-smoke | requires a Windows window station — real-attach lane owns the formal evidence |

#### `crates/ruviform-plugin-test-clap/tests/host_path.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 1377 | `editor_gui_verbs_over_real_child_hwnd` | 手動明記 | manual-hwnd-smoke | requires an interactive Windows window station — real-HWND lane |
| 1503 | `editor_verb_surface_over_real_child_hwnd` | 手動明記 | manual-hwnd-smoke | requires an interactive Windows window station — real-HWND lane |

#### `crates/ruviform-plugin-test-clap/tests/l1_real_test_plugin_e2e.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 4830 | `c5_editor_state_live_l1` | CI接続候補 | c5-feature-lane | requires the c5-fixture cdylib and its dedicated L1 runner |
| 4938 | `c5_editor_pair_exit_and_recreate_preserves_other` | CI接続候補 | c5-feature-lane | requires separately built c5-fixture and dedicated L1 runner |

#### `crates/ruviform-plugin-test-vst3/src/editor_view.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 2114 | `attached_creates_real_child_hwnd` | 手動明記 | manual-hwnd-smoke | requires a Windows window station — #631 real-dock lane owns the formal evidence |
| 2177 | `seam_verbs_drive_real_windows` | 手動明記 | manual-hwnd-smoke | requires a Windows window station — real HWND verification lane |

#### `crates/ruviform-plugin-test-vst3/tests/host_path.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 981 | `editor_verbs_drive_real_windows_through_bridge` | 手動明記 | manual-hwnd-smoke | requires a Windows window station — real HWND verification lane |
| 1804 | `editor_state_round_trips_twice_over_dedicated_l1` | CI接続候補 | c3-feature-lane | requires separately built matching c3-fixture runner and cdylib |

#### `crates/ruviform-ui-gpui/tests/dock_workbench.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 321 | `live_pixels_follow_the_gain_in_one_session` | CI接続候補 | gpui-offscreen-spike | requires a GPUI offscreen renderer (e.g. Vulkan on Mesa) |
| 447 | `scaled_themed_preview_is_painted_on_the_eventual_drop_target` | CI接続候補 | gpui-offscreen-spike | requires a GPUI offscreen renderer (e.g. Vulkan on Mesa) |

#### `crates/ruviform-ui-gpui/tests/golden_capture.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 469 | `real_window_capture_feeds_golden_compare_to_pass` | 手動明記 | manual-gui-l2-golden | opens a real OS window — needs a desktop session |
| 492 | `real_window_story_capture_sv_fader_dock` | 手動明記 | manual-gui-l2-golden | opens a real OS window — needs a desktop session |
| 522 | `real_window_story_capture_al_waveform_seek` | 手動明記 | manual-gui-l2-golden | opens a real OS window — needs a desktop session |

#### `crates/ruviform-ui-gpui/tests/offscreen.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 77 | `actual_offscreen_frame_is_nonblank_repeatable_and_changes_with_the_view` | CI接続候補 | gpui-offscreen-spike | requires a real GPUI offscreen GPU device |
| 239 | `repeated_readback_tracks_live_toolkit_input_and_never_reuses_lost_pixels` | CI接続候補 | gpui-offscreen-spike | requires a production GPUI renderer |
| 361 | `actual_scene_resizes_scales_and_rethemes_without_remounting` | CI接続候補 | gpui-offscreen-spike | requires a production GPUI renderer |
| 449 | `fixed_theme_batch_updates_real_pixels_only_after_all_mounts_validate` | CI接続候補 | gpui-offscreen-spike | requires a production GPUI renderer |

#### `crates/ruviform-vcs/tests/git_tree.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 231 | `reads_real_git_sha1_and_sha256_tree_output` | CI接続候補 | git-tree | requires Git with local SHA-1 and SHA-256 repository support |

#### `crates/ruviform-video-proc/src/icc.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 709 | `generate_fixtures` | 手動明記 | manual-icc-regen | one-shot fixture regeneration — run explicitly when the pinned engine changes |

#### `tools/plugin-fixtures/owner_sta_case.rs`

| 行 | 試験 | 分類 | グループ | ignore 理由（要約） |
| --- | --- | --- | --- | --- |
| 203 | `owner_sta_real_abi` | 手動明記 | manual-owner-sta | requires real Windows GUI session and separately built L1 fixture/runner |

### 分類グループの根拠

**os-publish-held-parent（7 件・CI 接続候補）**: Linux openat2 と descriptor link、TMPDIR 上の admitted filesystem を要求する rooted publish 経路の実ファイルシステム契約試験。設計意図は「対応しないホストで Unsupported を暗に Pass と見なさない」という正直性のゲートであり、ignore 理由は環境要件だけを挙げる。ubuntu-latest ランナーはカーネル・ファイルシステムともに要件を満たす見込みが高く、GUI・ハードウェアを必要としない。実システム上の状態往復検証であり、[POLICIES.md](../POLICIES.md) の OS-L1 相当として CI 適性のある検証である。

**l1-realabi-editor / l1-realabi-supervisor（9 件・CI 接続候補）**: 共通の前提はビルド済みの fixture cdylib と l1-runner。Floating UI hang 試験には専用の注入設定も要る。`test-l1-real-plugin` は既に同じ fixture 群をビルドして Windows 脚で実行しており、アーティファクト要件は lane がそのまま満たす。editor HWND を作成する試験が Windows ランナーのセッションで動くかは未検証であり、接続前に 1 回の実測が要る。`l1-realabi-supervisor` 系のうち 2 件は hidden の Floating ウィンドウを作ると明記しており、可視デスクトップは不要と読めるが、これも実測で確認する。

**c5/c3-feature-lane（3 件・CI 接続候補）**: `c5_editor_state_live_l1`・`c5_editor_pair_exit_and_recreate_preserves_other`・`editor_state_round_trips_twice_over_dedicated_l1` は editor の state plane を実 ABI で往復する検証で、GUI セッションを要求しない。c3/c5 fixture は振る舞いを変える fixture バリアントであり、lane 全体に有効化すると既存試験の前提を変えてしまうため、専用のビルドと選択を行う lane の追加が要る。現状はいかなる lane・workflow でもこの feature が有効化されず、この 3 件を選択する CI 経路は確認できない。今回の棚卸しで最も大きな穴である。

**gpui-offscreen-spike（6 件・CI 接続候補）**: GPUI offscreen レンダラの実 GPU デバイスを要求する。`test-ui-offscreen-xvfb` は実 X11 ウィンドウ経路であって offscreen レンダラ経路ではなく、これらをカバーしない。CI の ubuntu 脚で lavapipe（Mesa のソフトウェア Vulkan）による offscreen デバイスが初期化できるかは未検証であり、spike で確認してから xvfb 系 lane に接続する。`dock_workbench` の 2 件は `gpui-offscreen-test` feature と Linux に限定されており、もともと Linux 向けに書かれている。

**git-tree（1 件・CI 接続候補）**: 実 git バイナリで SHA-1/SHA-256 両形式のリポジトリを作り、`ls-tree -z -l` の実出力をデコードする結合試験。要件は git 2.29 以降だけで、CI ランナーの git はこれを満たす。GUI・ハードウェア・長時間実行のいずれもなく、数秒で終わる。

**manual-probe（7 件・手動明記）**: `merge_solver_deadline_timing_probe` と `l1_scale_probe` の 6 件は、印刷されたマイクロ秒や PROBE 行が証拠であり「portable な合否 oracle ではない」と設計が明示する計測プローブである。自動ゲートにすると閾値のない性能判定になり、ランナー差で不安定になる。手動明記が正しい。

**manual-hwnd-smoke（6 件・手動明記）**: in-src の HWND スモーク 3 件と `host_path.rs` の editor 動詞 3 件は、理由文が「window station が要る」「実 dock/attach レーンが正式な証拠を持つ」と述べる。正式証拠は手動の real レーン（`test-ui-plugin-dock-real*`）に帰属する設計であり、これらは開発者向けの簡易確認と位置づけられる。重複する簡易版を CI に足しても証拠は増えない。in-src 3 件はポンプ不要の hidden 親 HWND で動くため理論上はセッション 0 でも実行可能と読めるが、設計の明示を覆す検証は行わない。

**manual-gui-l2 / manual-gui-l2-golden / manual-webview2-gui（9 件・手動明記）**: 可視ウィンドウ・foreground 入力・PrintWindow/画面キャプチャを必要とし、理由文が interactive desktop / desktop session を明示する。対話セッション実機での手動検証であり、CI 接続の対象にならない。

**manual-webview2-probe（1 件・手動明記）**: 外部 WebView2 ランタイムとの互換性を代表確認するプローブで、子プロセスに再実行して COM 基盤の寿命を隔離する。可視ウィンドウを作らない点では CI 適性があるが、ランタイム非存在時に早期 return で終わる構造のため、CI に接続するなら「実行されたこと」の表明を先に追加する必要がある。現状のままでは手動プローブとする。

**manual-large-staged / manual-icc-regen / manual-wms / manual-poc-c2 / manual-owner-sta（6 件・手動明記）**: 4GiB 実ファイル境界レーン・ICC fixture 再生成ユーティリティ・Windows MIDI Services 診断ペア・C2 PoC レーン内試験・real GUI session を要求する owner STA 試験。いずれも環境前提または用途（計測・再生成・PoC）が手動運用を前提とする。

退役 (C) に確定できるものはなかった。全件に現行の ignore 理由と設計意図があり、実験終了や移行完了を示す証跡は確認できなかった。`manual-hwnd-smoke` の in-src 3 件は証拠の帰属が他レーンにあるため退役検討の対象になりうるが、「開発者が手元で即座に動かせる簡易確認」としての用途を否定できず、所有者確認なしに退役とは断定しない（§6 の P-9 参照）。

## 4. mise タスクの分類

現 HEAD の 122 タスクを、`.github/workflows/` の 5 workflow・`ci/provenance/full-ci.mjs`・`ci/pr/preflight.mjs`・`ci/pr/verify-fast.sh`・mise タスク間呼出と照合した。Phase 2 が挙げた未接続候補 27 件に、調査後に追加された検証系タスクを合わせて分類する。

### 4.1 CI 接続を提案するタスク（(A) 候補）

| タスク | 作業量・前回の参考値 | 根拠 |
| --- | --- | --- |
| `test-ci-tracker` | 数秒・137 pass | node のみ・オフライン・mock client。ci/tracker 固有の試験は未接続。共通の full-ci.test.mjs は test-ci-daily でも選択 |
| `test-ci-pr` | 約 4 秒 | node のみ・Rust 依存なしと説明にある。PR スコープ判定そのものの契約試験 |
| `check-architecture` | 約 4 秒 | node のみ。workspace index・layer 境界・architecture テストを包含する静的契約 |
| `check-sdk-features` | 約 13 秒 | SDK 依存プロファイル 23/23 を解決。cargo metadata ベースで決定的 |
| `test-rf281-provenance` | 約 40 秒・54 pass | node+git のみ・fixture リポジトリを一時生成するオフライン契約試験 |
| `lint-audio-real-input` | 1 crate の clippy 1 回 | `real-device` feature 配下の試験ターゲットは `lint-full`（デフォルト feature）では一切 lint されず、現在 lint 穴になっている |
| `codegen-theme-check` | 小 bin の cargo run 1 回 | 生成コード（`src/generated.rs`）の鮮度ゲート。drift はコンパイルでは検出できない |
| `test-sdk-ports` | 11 プロファイル × check/lint/test（分オーダー） | SDK port 契約の実行検証。コストが大きいため PR ゲートではなく Full/Daily 向け |
| `test-rf1826-win-sys-consumer` | 生成 consumer のビルド（分オーダー） | 依存グラフ衛生と Windows runtime probe の回帰ゲート。決定的だが中コスト |

### 4.2 手動明記とするタスク（(B)）

| タスク | 根拠 |
| --- | --- |
| `check` / `lint` / `test` / `build` / `fmt` / `setup` | AGENTS.md が定める開発者インターフェースそのものであり、CI lane ではない |
| `preflight` | push 前のローカルゲートとして AGENTS.md が義務付け済み |
| `verify-full` / `verify-sdk` | 開発者向け aggregate。CI は個別 lane を並列実行する設計であり、aggregate を CI に接続すると直列化で遅くなる |
| `check-linux` | Windows 開発ホストで unix 系コードを cross-check する補助 lane。Linux 脚がネイティブにカバーするため CI 接続は不要 |
| `update-workspace-index` / `render-workspace-index` | 検証ではなくメンテナンス用の生成ユーティリティ |
| `check-io-e2e` / `lint-io-e2e` / `test-io-e2e` | §4.3 の重複エイリアス群。退役検討の対象だが、現状は開発者の iteration 用近道として手動明記する |
| `check-io-file` / `lint-io-file` / `test-io-file` | 同上 |
| `test-plugin-core` / `lint-plugin-core` | 同上 |
| `test-ofx` / `test-ofx-bridge` / `lint-ofx` | 同上 |
| `poc-script-coexist-check/lint/test/run` | RF-SCRIPT-01 の PoC レーン。実験終了条件の確認待ち |
| `poc-native-dock-*` / `poc-vst3-editor` / `poc-clap-editor` | PoC レーン。同上 |
| `build-vaudio-driver` | 仮想オーディオドライバのビルド lane。M workflow は独自の手順でビルドしており、このタスクは開発者向け |
| `example-ui-gpui-*` | 開発者向けの起動例。実ウィンドウ操作には対話環境が必要 |
| `test-ui-rvf-ctl` / `test-ui-rvf-ctl-drive` | 手動の doctor と操作検証。doctor の判定を確認してから drive を実行 |
| 既に手動と明記済みの lane 群（`test-audio-real-input`・`test-midi-*`・`test-os-endpoint-*`・`test-ui-plugin-dock*`・`test-formal*`・`test-plugin-abi-validator`・`bench-frozen*`・`verify-docker*`・`test-io-e2e-corpus`・`test-ui-windowed-uitest`・`test-ui-real-*` 等） | mise.toml の description が既に manual/opt-in の根拠を明記している。入口は §5 |

### 4.3 退役検討の対象（(C) 提案につながる観察）

`test-io-e2e`・`test-io-file`・`test-plugin-core`・`test-ofx` 系の 11 タスクは、いずれもデフォルト feature の素の `cargo check/lint/test -p <pkg>` であり、カバレッジが二重に重複している。第一に `check-full`/`lint-full`/`test-full` が `--workspace --all-targets` で同じ対象を含む（これらの crate はすべて workspace メンバーである）。第二に generic な `mise run check <pkg>` / `lint <pkg>` / `test <pkg>` が同じ引数形を受け付ける。feature matrix を持つ lane（io-compression・io-structured・observability）とは性格が異なり、追加の検証面を持たない。

git の履歴では、generic タスク群は `c96d9c18`（issue #2 の mise 初期導入）で最初に作られ、`test-plugin-core` などはその後に追加された。mise の運用が generic 入口に統一された今、これらは「どの crate をまとめて検証するか」という知識を除けば純粋な重複である。退役の確定には所有者の確認が要るため、§6 の P-9 として提案に留める。

## 5. 手動実行入口の一覧

### 5.1 レーン接続済み試験の入口（手動 / 手動+M）

| 対象 | 入口 |
| --- | --- |
| 実オーディオ入力・出力（real_input_e2e 5 件） | `mise run test-audio-real-input`（実デバイス。NotRun は正直な終端） |
| 仮想オーディオ endpoint（virtual_endpoint 7 件） | `mise run test-audio-virtual-endpoint`（VB-CABLE/VAC 系ペア。M workflow でも実行） |
| 実 MIDI デバイス（midi-device / audio-plugin-bridge） | `mise run test-midi-real-device`（Windows。WMS 診断には隔離した診断ペアと `RVF_WMS_DIAGNOSTICS=1` が必要） |
| 仮想 MIDI loopback | `mise run test-midi-virtual-endpoint`（M workflow にも経路あり） |
| OS endpoint wiring（os_endpoint 4 件） | `mise run test-os-endpoint-wiring`（M workflow でも脚別実行） |
| VST3 OS MIDI e2e | `mise run test-os-endpoint-midi-e2e`（M workflow にも経路あり） |
| io-e2e corpus replay | `mise run test-io-e2e-corpus`（seed 固定の bounded replay） |
| windowed uitest | `mise run test-ui-windowed-uitest`（対話デスクトップ） |
| wasapi clock probe 2 件 | M workflow `virtual-audio-driver-probe` の専用ステージ（mise レーンなし） |

### 5.2 未接続試験（手動明記分）の入口

| 試験 | 入口と前提 |
| --- | --- |
| `large_staged_4gib_boundary` | `mise run test ruviform-io-e2e --test large_staged -- --ignored --nocapture`。4GiB+1 程度の空きが要る。容量不足は NotRun として正直に終わる |
| `merge_solver_deadline_timing_probe` | `cargo test -p ruviform-plugin-core --lib merge_solver_deadline_timing_probe -- --ignored --nocapture` |
| l1_scale_probe 6 件 | `cargo test -p ruviform-plugin-host --test l1_scale_probe -- --ignored --nocapture --test-threads=1`（ファイルヘッダの記載どおり。`L1_PROBE_*` で設定） |
| `generate_fixtures`（icc） | `cargo test -p ruviform-video-proc --features icc generate_fixtures -- --ignored`。pin 済みエンジンを変えたときだけ実行し、fixture を再生成する |
| `qualified_ump_adapter` | `RVF_WMS_DIAGNOSTICS=1 cargo test -p ruviform-midi-device --features windows-midi-services --test loopback qualified_ump -- --ignored`。Microsoft 診断ペアを他の利用から隔離すること |
| gui.rs topology 2 件 | 対話 Windows デスクトップで `cargo test -p ruviform-plugin-export --lib input_owner -- --ignored` / `--lib floating_container -- --ignored` |
| `webview2_environment_completion_observes_sta_owner_thread` | `cargo test -p ruviform-plugin-export --lib webview2 -- --ignored --nocapture`（WebView2 ランタイムが要る） |
| host_path editor 動詞 3 件 | 対話 Windows セッションで fixture ビルド後に `cargo test -p ruviform-plugin-test-clap --test host_path editor_ -- --ignored` / vst3 は `--test host_path editor_verbs -- --ignored` |
| in-src HWND スモーク 3 件 | 対話 Windows セッションで `cargo test -p ruviform-plugin-test-clap --lib -- --ignored` / `cargo test -p ruviform-plugin-test-vst3 --lib -- --ignored`（各 crate の ignore 済み lib 試験はこれらだけ） |
| golden_capture 3 件 | `cargo test -p ruviform-ui-gpui --features gpui --test golden_capture -- --ignored`（Windows の対話デスクトップ） |
| `real_closed_endpoint_control`・c2_poc 2 件 | Windows で VST3 の cdylib と専用 L1 runner をビルド後に `cargo test -p ruviform-plugin-dock-test --features c2-poc --lib -- --ignored`（visible ウィンドウ系は対話デスクトップ） |
| webview2 real-abi 2 件・owner affinity 系（手動実行する場合） | `cargo build -p ruviform-plugin-test-vst3 -p ruviform-plugin-test-clap --features l1-runner` の後 `cargo test -p ruviform-plugin-export --test l1_runner_e2e -- --ignored --test-threads=1`（対話 Windows デスクトップと WebView2 Runtime が必要。個別選択を推奨） |
| `owner_sta_real_abi` | real Windows GUI セッションで `cargo build -p ruviform-plugin-test-clap --features c5-fixture`（vst3 は c3-fixture）の後、`cargo test -p ruviform-plugin-test-clap --features c5-fixture --test l1_real_test_plugin_e2e owner_sta -- --ignored` |
| c5/c3 state 系 3 件（手動実行する場合） | 上と同じ feature ビルドの後、各 cargo test にも CLAP は `--features c5-fixture`、VST3 は `--features c3-fixture` を指定。c5 は `--test l1_real_test_plugin_e2e c5_editor -- --ignored`、c3 は `--test host_path editor_state -- --ignored` |
| held_parent 7 件（Linux） | Linux ホストで `cargo test -p ruviform-io-file --test os_publish -- --ignored --skip child_create_new_once`。openat2・descriptor link・TMPDIR 上の admitted filesystem が前提 |
| offscreen 4 件 / dock_workbench 2 件（手動実行する場合） | offscreen は `cargo test -p ruviform-ui-gpui --features gpui-offscreen-test --test offscreen -- --ignored`、dock_workbench は Linux で `cargo test -p ruviform-ui-gpui --features gpui-offscreen-test --test dock_workbench -- --ignored`。GPU/vulkan デバイスが要る |
| `reads_real_git_sha1_and_sha256_tree_output` | git 2.29 以降の環境で `cargo test -p ruviform-vcs --test git_tree -- --ignored` |

## 6. 別 PR への提案

いずれもこの文書では実施しない。workflow・製品コードの変更を伴うため、個別 PR で検証つきで行う。

- **P-1（CI 接続・低コスト群）**: `test-ci-tracker`・`test-ci-pr`・`check-architecture`・`check-sdk-features` を `test-ci-static` に追加する。CI での増分を計測し、architecture 境界・workspace index・CI ツール自身の契約が PR ゲートに入る。`test-ci-static` は Full CI と PR fast check の両方で実行されるため、片方だけにしたい場合は配置を分ける判断が要る。
- **P-2（CI 接続・中コスト群）**: `test-rf281-provenance`（40 秒）と `codegen-theme-check`（小ビルド）を Full CI の Linux 脚に追加する。`lint-audio-real-input` は `lint-full` の直後に 1 行追加で lint 穴が塞がる。いずれもキャッシュ共有の効く既存脚への追加がよい。
- **P-3（c3/c5 fixture lane の新設）**: c3/c5 fixture をビルドし、該当試験だけを選択する Windows 脚の lane を追加する。現状、実 ABI state 検証 3 件を自動選択する最重要の提案。lane 全体への feature 有効化は既存試験の前提を変えるため、ビルドと選択を分離する形が要る。
- **P-4（実 ABI editor/supervisor 接続）**: `l1_runner_e2e` と `l1_supervisor_real_abi_e2e` の 候補 9 件について、まず Windows ランナーで 1 回手動実行して pass を確認し、`test-l1-real-plugin` の Windows 脚に `--test l1_runner_e2e`（plugin-export）と host 側の選択を追加する。§3 の候補名で絞り、対話・WebView2 試験を除く。host の `real_abi_floating_ui_hang_recovers_with_confirmed_forced_kill_vst3_and_clap` だけは別プロセスで `RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58` を設定する。editor HWND の生成がセッション 0 で失敗する場合は hidden 系に限定する。
- **P-5（os_publish held_parent 接続）**: ubuntu 脚で `os_publish` の held_parent 7 件が pass するかを 1 回実測し、pass するなら Linux 脚に `--ignored --skip child_create_new_once` 選択のステップを追加する。admitted filesystem でない環境では fail になる設計のため、ランナー環境の確認が接続の前提条件である。
- **P-6（GPUI offscreen spike）**: ubuntu+lavapipe で `render_offscreen` のデバイス初期化を検証する spike を行い、成功なら `test-ui-offscreen-xvfb` 系に offscreen.rs と dock_workbench（gpui-offscreen-test）の選択を追加する。
- **P-7（git_tree 接続済み）**: Linux Full CI の既存 `test-full` 内で `reads_real_git_sha1_and_sha256_tree_output` の選択を確認し、`--ignored --exact` で実行する。通常のローカルテストと他 OS は従来どおり opt-in。
- **P-8（test-sdk-ports / test-rf1826 の Full・Daily 接続）**: コストが分オーダーのため PR ゲートにはせず、Full CI の単独ジョブまたは Daily に接続する。sdk-ports には `--windows` 行があるため、Windows 脚の扱いを決める必要がある。
- **P-9（退役検討・所有者確認）**: §4.3 の重複エイリアス 11 タスクと、証拠帰属が他レーンにある in-src HWND スモーク 3 件について、利用実態を所有者に確認し、不要なら mise タスク削除・試験削除の PR を出す。poc-script-coexist 系は RF-SCRIPT-01 の実験終了条件の確認とあわせて判断する。

## 7. 調査方法と再検証

- ignore の列挙: `git ls-files "*.rs"` を行頭属性で走査し、prose 中の言及を除外。240 件は Phase 2 の計数と一致する。
- lane 選択の抽出: mise.toml の `--ignored` を含むタスクを全件洗い出し、package・feature・`--test` 選択を対象ファイルに写像した。
- 未接続判定: `.github/workflows/*.yml`・`ci/provenance/full-ci.mjs`・`ci/pr/*`・mise タスク間呼出の静的文字列照合。feature ゲートは lane の有効化 feature と個別に突き合わせた。
- §4.1 の秒数・pass 数は元の棚卸し（`f05abba6`）に記載された Windows 開発環境の参考値。今回の静的照合では再測定しておらず、CI の所要時間や現 HEAD の成功実績には使わない。
- この文書自体の検証: `node --test ci/summary/tests/instruction-routes.test.mjs ci/summary/tests/doc-paths.test.mjs`（docs のみの変更であること）と `mise run preflight`。

## 付録. 接続済み試験の内訳（185 件）

| ファイル | 実行経路 | 種別 | 件数 |
| --- | --- | --- | --- |
| `ruviform-audio-device/tests/real_input_e2e.rs` | test-audio-real-input [manual] | lane | 5 |
| `ruviform-audio-device/tests/virtual_endpoint.rs` | test-audio-virtual-endpoint [manual+M] | lane | 7 |
| `ruviform-audio-plugin-bridge/tests/midi_wiring.rs` | test-midi-real-device [manual] | lane | 1 |
| `ruviform-audio-plugin-bridge/tests/support/real_chunk_pcm.rs` | test-midi-real-device [manual] | lane | 5 |
| `ruviform-audio-test/tests/cpal_wasapi_clock_probe.rs` | virtual-audio-driver-probe (M) | workflow | 1 |
| `ruviform-audio-test/tests/native_wasapi_clock_probe.rs` | virtual-audio-driver-probe (M) | workflow | 1 |
| `ruviform-audio-test/tests/os_endpoint.rs` | test-os-endpoint-wiring [manual+M] | lane | 4 |
| `ruviform-io-e2e/tests/corpus_replay.rs` | test-io-e2e-corpus [manual] | lane | 1 |
| `ruviform-io-file/tests/os_publish.rs` | create_new_contention_multi_process (test-full, CI) | indirect | 1 |
| `ruviform-midi-device/src/os/windows.rs` | test-midi-real-device [manual] | lane | 1 |
| `ruviform-midi-device/src/os/windows_output.rs` | test-midi-real-device [manual] | lane | 1 |
| `ruviform-midi-device/tests/loopback.rs` | test-midi-virtual-endpoint [manual+M] | lane | 3 |
| `ruviform-midi-device/tests/loopback/wms.rs` | test-midi-virtual-endpoint [manual+M] | lane | 1 |
| `ruviform-midi-device/tests/output_ports.rs` | test-midi-real-device [manual] | lane | 1 |
| `ruviform-midi-device/tests/ports.rs` | test-midi-real-device [manual] | lane | 1 |
| `ruviform-plugin-clap/tests/l1_real_adapter_e2e.rs` | test-l1-real-plugin [CI] | ci | 3 |
| `ruviform-plugin-test-clap/tests/l1_dynamic_params_e2e.rs` | test-l1-real-plugin [CI] | ci | 2 |
| `ruviform-plugin-test-clap/tests/l1_fault_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 23 |
| `ruviform-plugin-test-clap/tests/l1_generic_artifact_runner_e2e.rs` | test-l1-real-plugin [CI] | ci | 11 |
| `ruviform-plugin-test-clap/tests/l1_offline_render_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 2 |
| `ruviform-plugin-test-clap/tests/l1_real_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 19 |
| `ruviform-plugin-test-clap/tests/l1_stateful_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 13 |
| `ruviform-plugin-test-clap/tests/l1_stateful_test_plugin_e2e/stateful_tail.rs` | test-l1-real-plugin [CI] | ci | 1 |
| `ruviform-plugin-test-vst3/tests/l1_dynamic_params_e2e.rs` | test-l1-real-plugin [CI] | ci | 2 |
| `ruviform-plugin-test-vst3/tests/l1_fault_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 25 |
| `ruviform-plugin-test-vst3/tests/l1_generic_artifact_runner_e2e.rs` | test-l1-real-plugin [CI] | ci | 9 |
| `ruviform-plugin-test-vst3/tests/l1_offline_render_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 2 |
| `ruviform-plugin-test-vst3/tests/l1_real_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 18 |
| `ruviform-plugin-test-vst3/tests/l1_stateful_test_plugin_e2e.rs` | test-l1-real-plugin [CI] | ci | 15 |
| `ruviform-plugin-test-vst3/tests/os_endpoint_midi_e2e.rs` | test-os-endpoint-midi-e2e [manual+M] | lane | 1 |
| `ruviform-plugin-vst3/tests/l1_real_adapter_e2e.rs` | test-l1-real-plugin [CI] | ci | 3 |
| `ruviform-ui-gpui/tests/windowed_uitest.rs` | test-ui-windowed-uitest [manual] | lane | 2 |
