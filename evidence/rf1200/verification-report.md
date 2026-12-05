# rf#1200 scheduled control contract 検証 evidence

## 対象

- verification target SHA: `d72dc9044f8fd69a98f6cd1b3a2244090e456541`
- 取り込み済み `origin/main`: `3fcdc3ed2f6cc7a88cb4614ac769dac3044d4c3d`（merge-base も同じ。round-1 検証前に fetch し、追加 merge は不要だった）
- 検証時 branch: `feat/1200-scheduled-control-contract`
- OS/Arch: Windows 11 / x86_64
- 実行環境: Orca worktree `G:/orca/workspaces/ruviform/rf1200-control-contract`
- 検証種別: ローカル検証（変更範囲の検証）。merge後 main SHA に対する必須CIが統合検証の証拠であり、このファイルは統合受入の成功証拠にしない。
- 注: この report と `prek-files.txt` の更新自体は target SHA の後に commit される evidence-only 差分である。production/test/docs の検証対象は上記 target SHA の内容である。

## round-1 の修正対象

1. device restart の stale scheduled rejection receiptで、`requested_frame` が旧 epoch の request frame identity を保つように修正した。
2. 単一 pending item に帰属できる `UnrepresentableBoundary` faultへ caller-supplied correlation tokenを echo するように修正した。共有/non-attributable faultは `None` のままである。
3. fail-closed late regressionを、transport state、transport/plan generation、live plan identity、delivered eventsの before/after を直接 assertする形へ強化した。
4. scheduler pending budget不足による `Full`、stamp conflict、RT-stage `VaultExceeded` / `CapabilityStale` を table-driven rowで実行し、全 itemの terminal typed report、token echo、valid prefixの vault/stamp/apply非 commitを外部観測で固定した。stamp table full rowは現行 invariant では vault不足に先行されて scheduled groupでは到達できないため、test-specを legacy pathに限定する形へ修正した。
5. design docを最終実装へ合わせ、plan retentionを group sequence単位で解放する設計、実在する `schedule_control_group` API、fault attribution rule、restart receipt frame identityを記録した。

## canonical lane 結果（target SHA で再実行）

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
| `mise exec -- prek run --files <prek-files.txt entries>` | 0 | Pass | `prek-files.txt` |

raw `.log` は repository の `.gitignore` 方針により commit せず、exit code と必要な test名を本 report と `lane-summary.txt` に記録する。cargo 直接実行は使わず、上記はすべて canonical mise laneである。

失敗と再実行: 最初の round-1 検証では target `abb985c78527f65d204096fdf972fbcaefc46f42` に対し `mise run lint ruviform-audio-plugin-bridge` が exit 101 で失敗した。原因は追加した table-driven test helperの `unused_variables` / `needless_range_loop` / `type_complexity` であり、productionコードや検証条件の問題ではなかった。`d72dc9044f8fd69a98f6cd1b3a2244090e456541` で test code を修正し、全 canonical laneを再実行して exit 0 を確認した。失敗を Passとして扱っていない。

## 実行された rf#1200 regression test

### core (`mise run test ruviform-media-core`)

- `transport_schedule::tests::scheduled_group_public_contract_echoes_absolute_frame_and_token`
- `transport_schedule::tests::scheduled_past_apply_at_is_rejected_without_apply`
- `transport_schedule::tests::scheduled_future_items_apply_exact_frame_in_fifo_order`
- `transport_schedule::tests::scheduled_group_epoch_mismatch_is_atomic_and_typed`
- `transport_schedule::tests::scheduled_device_restart_rejects_stale_epoch_without_apply`
- `transport_schedule::tests::scheduled_single_item_boundary_fault_echoes_correlation_token`
- `transport_schedule::tests::legacy_past_pending_applies_at_callback_start`
- `transport_schedule::tests::rt_scheduled_group_stage_and_apply_no_alloc`

結果: 117 unit tests + 35 doctests passed, 0 failed。round-1で追加・強化した `requested_frame` identity assertion、fault token echo、transport state/live plan/event delivery非変化 assertionを含む。

### bridge (`mise run test ruviform-audio-plugin-bridge`)

- `scheduled_mixed_group_drains_fifo_in_one_callback`
- `scheduled_group_larger_than_ctrl_drain_max_commits_in_one_callback`
- `scheduled_group_apply_in_past_rejects_whole_group`
- `scheduled_group_failures_have_no_partial_effects`
- `scheduled_group_rt_failure_rows_have_no_partial_commit`
- `scheduled_group_vault_exceeded_rejects_without_partial_install`
- `scheduled_group_capability_stale_rejects_without_partial_install`
- `scheduled_mixed_sequence_correlates_by_caller_token`
- `rt_scheduled_group_drain_stage_apply_report_no_alloc`

結果: `scheduled_control` 9 tests passed, 0 failed。crate全体の既存 `frame_base` / `param_delivery` / `midi_wiring` / `e2e` / `offline_attestation` 等も成功条件を弱めず通過した。`scheduled_group_rt_failure_rows_have_no_partial_commit` は scheduler pending `Full`、RT-stage `VaultExceeded`、RT-stage `CapabilityStale`、`ParamStampConflict` の4 rowを実行する。

## RT lane の zero-match 防止 evidence

`mise run test-rt` の log には次の rf#1200 test名が出力されている。zero-matchを Passにしていない。

- `rt_scheduled_group_drain_stage_apply_report_no_alloc ... ok`
- `transport_schedule::tests::rt_scheduled_group_stage_and_apply_no_alloc ... ok`

bridge RT testの measurement windowは `PluginNode::process` 1 callbackであり、control pop、group validation、core scheduler staging/apply、receipt production、report pushを含む。core RT testの windowは `stage_scheduled_group` と `run_callback` を含む。plan builder、Arc生成、graph/runtime構築、初回 warm-upは window外である。round-1の fault correlation / rejection production 変更後も両 testが Passした。

## AC対応メモ

| AC | result | evidence |
| --- | --- | --- |
| absolute due + caller token | Pass | core public contract testが exact frameと token echoを確認 |
| fail-closed late | Pass | core/bridge late testsが `ApplyInPast`、non-apply、transport state/live plan/event delivery非変化を確認 |
| future exact frame / FIFO | Pass | core exact frame/FIFO test |
| epoch mismatch / restart stale epoch | Pass | core atomic epoch test、restart test、bridge mixed sequence rejection。restart rejectionの `requested_frame` が旧epochの request frameを保つ |
| mixed atomic group FIFO | Pass | bridge mixed group test |
| drain cap非分割 | Pass | 33 item groupが同一 callbackで 33件 apply |
| failure taxonomy partial無し | Pass | control queue `Full`/`TooLarge`/`FrameBaseMismatch` に加え、scheduler pending `Full`/RT-stage `VaultExceeded`/`CapabilityStale`/stamp conflictの terminal reportと vault/stamp/apply非commitを確認 |
| mixed sequence correlation | Pass | accepted/rejected groupsと単一item boundary faultが caller tokenで解決できる |
| RT NoAlloc/NoBlock | Pass | 上記2つの `rt_` testが test-rt logで実行され `ok` |
| legacy compatibility | Pass | `legacy_past_pending_applies_at_callback_start` と既存 bridge tests |

## design-first 手順差分の正直な記録

round-0の commit系列では production commit `2727327d` / `3d282a2e` が docs commit `3f5e3976` より先に並んでおり、commit済み証跡だけでは design-first を確認できない。round-0当時のローカルな未commit作業順を示す追加証拠は残っていないため、このPRでは design-first が守られたとは主張しない。commit系列の書き換えや偽装は行っていない。

round-1では、needs-fixで指摘された contract correctness の code/test修正を `cdd1205b` で先に確定し、最終実装に合わせる docs/test-spec修正を `abb985c7` で行い、lint指摘のみを `d72dc904` で修正した。これは新規機能の design-first証跡ではなく、既存PRに対する修正ラウンドの証跡である。今後は証跡が分かれるよう、設計変更と実装変更の意図を commit単位で明示する。

## pstack Verification 分類

| 分類 | result | 根拠 |
| --- | --- | --- |
| Runtime Verification | Pass | 上記 canonical mise lanes、RT lane、direct downstream compile check (`ruviform-audio-test`)、prekを target SHAで実行し exit 0。 |
| Formal Verification | NotRun | 新規 proof targetを追加していない。本sliceは runtime contract implementationであり、repo routine convention上 Kani/Lean を必須化しない。既存の形式的保証を実行済みと主張しない。 |
| session-subagent / independent review | NotRun | worker指示で sub-dispatch/helper workerを使わず、本sliceを単一workerで実施した。独立reviewを実行済みとは主張しない。 |

## OS-L1 / GUI-L2 / EXT-L3

- OS-L1 Windows: Pass（上記 lane）。
- OS-L1 macOS/Linux: NotRun。ローカルWindows結果で代替しない。merge後の対象SHA CI証拠が必要。
- GUI-L2: NotApplicable。headless scheduling/control contractであり、実window pathを変更していない。
- EXT-L3: NotApplicable。実OS audio device/backendと実plugin ABI host pathを変更していない。

## 未検証 / 注意

- 3OS統合検証は merge後の対象SHA CIで確認する。
- report lossを人為的に満たす long-run soak は実施していない。bounded lossは overflow counterで観測する contractであり、成功へ畳み込まない。
- mutation testingは repo routine conventionで要求されないため NotRun。
- `ParamStampOverflow` のscheduled group独立経路は現行 invariant上到達不能であり、未実装成功として扱っていない。test-specはこの rowを legacy stamped install pathに限定した。
