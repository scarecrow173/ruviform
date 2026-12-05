# rf#1200 scheduled control contract 検証 evidence

## 対象

- base SHA: `543dced72218c93df510896a618024fe4eb80748`
- 検証時 branch: `feat/1200-scheduled-control-contract`
- OS/Arch: Windows 11 / x86_64
- 実行環境: Orca worktree `G:/orca/workspaces/ruviform/rf1200-control-contract`
- 検証種別: ローカル検証（変更範囲の検証）。merge後 main SHA に対する必須CIが統合検証の証拠であり、このファイルは統合受入の成功証拠にしない。

## canonical lane 結果

| lane | exit code | result | evidence |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | `lane-summary.txt` |
| `mise run check ruviform-media-core` | 0 | Pass | `lane-summary.txt` |
| `mise run lint ruviform-media-core` | 0 | Pass | `lane-summary.txt` |
| `mise run test ruviform-media-core` | 0 | Pass | `lane-summary.txt` |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | `lane-summary.txt` |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | `lane-summary.txt` |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | `lane-summary.txt` |
| `mise run test-rt` | 0 | Pass | `lane-summary.txt` |
| `mise run check ruviform-audio-test` | 0 | Pass | `lane-summary.txt` |

`mise exec -- prek run --files <changed files>` は exit code 0 で Pass。対象ファイル一覧は `prek-files.txt`。raw `.log` は repository の `.gitignore` 方針により commit せず、exit code と必要な test名を本 report と `lane-summary.txt` に記録する。

## 実行された rf#1200 regression test

### core (`mise run test ruviform-media-core`)

- `transport_schedule::tests::scheduled_group_public_contract_echoes_absolute_frame_and_token`
- `transport_schedule::tests::scheduled_past_apply_at_is_rejected_without_apply`
- `transport_schedule::tests::scheduled_future_items_apply_exact_frame_in_fifo_order`
- `transport_schedule::tests::scheduled_group_epoch_mismatch_is_atomic_and_typed`
- `transport_schedule::tests::scheduled_device_restart_rejects_stale_epoch_without_apply`
- `transport_schedule::tests::legacy_past_pending_applies_at_callback_start`
- `transport_schedule::tests::rt_scheduled_group_stage_and_apply_no_alloc`

結果: 116 unit tests + 35 doctests passed, 0 failed。

### bridge (`mise run test ruviform-audio-plugin-bridge`)

- `scheduled_group_public_contract` 相当として `scheduled_mixed_group_drains_fifo_in_one_callback`
- `scheduled_group_apply_in_past_rejects_whole_group`
- `scheduled_group_larger_than_ctrl_drain_max_commits_in_one_callback`
- `scheduled_group_failures_have_no_partial_effects`（Full / TooLarge / FrameBaseMismatch / VaultExceeded / CapabilityStale rows）
- `scheduled_group_vault_exceeded_rejects_without_partial_install`
- `scheduled_group_capability_stale_rejects_without_partial_install`
- `scheduled_mixed_sequence_correlates_by_caller_token`
- `rt_scheduled_group_drain_stage_apply_report_no_alloc`

結果: scheduled_control 8 tests passed。crate全体も passed。既存 `frame_base` / `param_delivery` / `midi_wiring` / `e2e` は成功条件を弱めず通過した。

## RT lane の zero-match 防止 evidence

`mise run test-rt` の log には次の rf#1200 test名が出力されている。zero-match を Pass にしていない。

- `rt_scheduled_group_drain_stage_apply_report_no_alloc ... ok`
- `transport_schedule::tests::rt_scheduled_group_stage_and_apply_no_alloc ... ok`

bridge RT testの measurement windowは `PluginNode::process` 1 callbackであり、control pop、group validation、core scheduler staging/apply、receipt production、report pushを含む。core RT testの windowは `stage_scheduled_group` と `run_callback` を含む。plan builder、Arc生成、graph/runtime構築、初回 warm-upは window外である。

## AC対応メモ

| AC | result | evidence |
| --- | --- | --- |
| absolute due + caller token | Pass | core public contract testが exact frameと token echoを確認 |
| fail-closed late | Pass | core/bridge late testsが `ApplyInPast`、non-apply、token echoを確認 |
| future exact frame / FIFO | Pass | core exact frame/FIFO test |
| epoch mismatch / restart stale epoch | Pass | core atomic epoch test、restart test、bridge mixed sequence rejection |
| mixed atomic group FIFO | Pass | bridge mixed group test |
| drain cap非分割 | Pass | 33 item groupが同一 callbackで 33件 apply |
| failure taxonomy partial無し | Pass | table-driven failure rowsと vault/capability詳細 test |
| mixed sequence correlation | Pass | accepted/rejected groupsが caller tokenで解決 |
| RT NoAlloc/NoBlock | Pass | 上記2つの `rt_` testが test-rt logで実行 |
| legacy compatibility | Pass | `legacy_past_pending_applies_at_callback_start` と既存 bridge tests |

## pstack Verification 分類

| 分類 | result | 根拠 |
| --- | --- | --- |
| Runtime Verification | Pass | 上記 canonical mise lanes、RT lane、direct downstream compile check (`ruviform-audio-test`) を実行し exit 0。 |
| Formal Verification | NotRun | 新規 proof targetを追加していない。本sliceは runtime contract implementationであり、repo routine convention上 Kani/Lean を必須化しない。既存の形式的保証を実行済みと主張しない。 |
| session-subagent / independent review | NotRun | worker指示で sub-dispatch/helper workerを使わず、本sliceを単一workerで実施した。cheaper bulk-readは API調査補助であり independent reviewとして計上しない。 |

## OS-L1 / GUI-L2 / EXT-L3

- OS-L1 Windows: Pass（上記 lane）。
- OS-L1 macOS/Linux: NotRun。ローカルWindows結果で代替しない。merge後の対象SHA CI証拠が必要。
- GUI-L2: NotApplicable。headless scheduling/control contractであり、実window pathを変更していない。
- EXT-L3: NotApplicable。実OS audio device/backendと実plugin ABI host pathを変更していない。

## 未検証 / 注意

- 3OS統合検証は merge後の対象SHA CIで確認する。
- report lossを人為的に満たす long-run soak は実施していない。bounded lossは overflow counterで観測する contractであり、成功へ畳み込まない。
- mutation testingは repo routine conventionで要求されないため NotRun。
