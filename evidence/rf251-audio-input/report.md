# RF251 Audio Input OS-L1 / Virtual EXT-L3 証拠照合 report — Issue #251

- Issue: https://github.com/scarecrow173/ruviform/issues/251
- 対象 SHA（候補 SHA）: `9b9cf71e6d848247399491ded86372d17445727c`（2026-12-05 最終確認時点の `origin/main` HEAD。作業開始時は `b50dd296acee936bb218fd7c4a3e4c708f4da951`、最終検証中に `9b9cf71e` へ進行。直前の Full CI 対象 SHA は `f8d6d7e5a91e5c1c4106cf24355eba166b21d233`）
- 収集日: 2026-12-05
- 作業 branch: `docs/251-virtual-extl3-evidence-refresh`
- 本 slice の範囲: Issue #251 受入条件のうち、Virtual-first 移行（行1）、既存 CI OS-L1 照合（行4）、非 Windows backend 契約の sanity check（行5の副次確認）、Windows 仮想 Endpoint EXT-L3（行6）、macOS/Linux L1（行7）、能力別判定 matrix（行8）の証拠更新。コード変更なし・CI 増設なし・workflow dispatch/rerun なし。GitHub 上の受入チェックボックス更新、Issue comment、close 判定は行わない。
- 前回証拠: PR #604/#929 で確立された形式を踏襲しつつ、前回対象 SHA `fc355d5c`・補助 run 45248600736・`NotRun—gate（#629/#762）` 記述を、2026-12-05 時点の候補 SHA と既存の completed run/artifact/log で更新する。

## 1. 対象 SHA の CI 状態（最重要の正直な記録）

**対象 SHA `9b9cf71e` に対する completed `ci`/`daily-ci` run は、最終確認時点で存在しない。**

- `gh api repos/scarecrow173/ruviform/actions/runs?head_sha=9b9cf71e…&status=completed` では run が返らず、`gh run list --commit 9b9cf71e` でも `ci`/`daily-ci`/`virtual-audio-driver-probe` の completed run は確認できなかった（2026-12-05 最終確認時点）。作業開始時点の候補だった `b50dd296` でも、`ci`/`daily-ci`/`virtual-audio-driver-probe` ではなく `ci-issue-tracker-reconcile` run [47349103142](https://github.com/scarecrow173/ruviform/actions/runs/47349103142) のみが存在した。
- `ci.yml` は workflow_dispatch 専用であり、通常の main push では起動しない。`9b9cf71e` は `test(audio): endian repacking oracle を追加` であり、まだその SHA を対象にした Full CI は実行されていない。
- したがって **対象 SHA `9b9cf71e` の OS-L1 統合検証は `NotRun`（Pending）** である。以下の OS-L1 CI 証拠は、直近 completed success run と、`ruviform-audio-device`/`ruviform-audio-core`/`ruviform-audio` の差分ゼロを組み合わせた補助証拠にすぎず、対象 SHA 自体を Pass に繰り上げない（`POLICIES.md` §3・§5）。
- CI の待機、workflow_dispatch、rerun は実施していない。fresh run が必要かどうかは Coordinator 判断事項として残す。

## 2. OS-L1 証拠 run の選定と SHA 差分

| 項目 | 値 |
| --- | --- |
| 採用 run（補助証拠） | Full CI `ci.yml` workflow_dispatch run [47318050683](https://github.com/scarecrow173/ruviform/actions/runs/47318050683) — 2026-12-04T10:40:00Z 開始、conclusion=`success` |
| run の対象 SHA | `f8d6d7e5a91e5c1c4106cf24355eba166b21d233`（`ci-summary` で `EXPECTED_SHA` = event sha = workflow sha = 各 checkout leg の実測 SHA 一致を確認） |
| ci-summary | job [144995504272](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144995504272) — verdict=`PASS`。17 lane group 全て result=`success`/verdict=`Pass`、22 checkout leg 全て SHA `f8d6d7e5` で verdict=`Pass` |
| daily-ci の関連 run | `daily-ci` scheduler run [47317987734](https://github.com/scarecrow173/ruviform/actions/runs/47317987734) @ `f8d6d7e5` completed success。OS-L1 の job log 照合は同 SHA の Full CI run 47318050683 を用いた |
| 対象 SHA との差分 | `git diff f8d6d7e5..9b9cf71e` では `crates/ruviform-audio-test/src/oracle.rs`・`crates/ruviform-audio-test/tests/oracle.rs` が変更されている（`9b9cf71e` の endian repacking oracle）。一方で **`crates/ruviform-audio-device`・`crates/ruviform-audio-core`・`crates/ruviform-audio` の差分はゼロ**。`drivers/`・`tools/`・`.github/`・`mise.toml`・`Cargo.toml`・`Cargo.lock` にも差分なし |
| 判定 | run 47318050683 は `ruviform-audio-device` 実装コードが対象 SHA と同一であることを示す補助証拠として使えるが、`ruviform-audio-test` の oracle 追加をカバーせず、SHA も異なるため **対象 SHA `9b9cf71e` の Pass にはしない** |

## 3. 検証スコープと Oracle（OS-L1）

| 項目 | 内容 |
| --- | --- |
| OS | `windows-latest` / `ubuntu-latest` / `macos-latest`（GitHub hosted runner） |
| 採用 Feature | workspace default のみ。`check-full`/`lint-full`/`test-full` は `--all-features` なしで、opt-in feature `real-device`/`realtime`/`pipewire-backend` は CI の通常 lane で有効化されない |
| Device/Format | CI 上は実 Device なし。mock backend・cpal host の headless 経路・型付きエラー面のみ。実機証拠は PR #568/#581（Windows/Audient iD4/WASAPI）を過去証拠として保持する |
| Run URL / Oracle | run 47318050683。Oracle = 各 job/step success、cargo test の `test result` 集計行、`checkout-sha-*` artifact の実測 SHA、`ci-summary` の fail-closed verdict、および本 report が確認した job log 内のテスト名・件数 |
| 新規 CI Workflow | 作成していない（既存 run/log/artifact のみを使用） |

## 4. audio-device 関連 job/log 証拠（run 47318050683、SHA `f8d6d7e5`）

`ruviform-audio-device` の直接カバーは `verify`（ubuntu/windows）・`verify-macos`・`rt-verify`（ubuntu）である。`bench`/`icc-verify`/`compression-verify`/`io-structured-verify`/`ui-*`/`l1-real-verify` は audio-device を対象としない。`msrv-verify` の対象にも audio-device は含まれない。

| job | OS | audio-device 関連の観測（job log 実測） | job URL |
| --- | --- | --- | --- |
| verify | ubuntu-latest | `lint-full`（clippy `-D warnings`）と `test-full` で `ruviform-audio-device` を compile/test。lib unittests **63 passed**（`convert`/`device`/`error`/`host_impl`/`stream` の timestamp・clock・RT・error 写像 tests 含む）、`tests/mock_backend.rs` **4 passed**、`tests/mock_input_backend.rs` **13 passed**（`rt_input_callback_handoff_allocates_nothing`・`rt_input_callback_queue_pressure_stays_bounded`・`same_clock_correlation_via_clock_domain`・`scripted_errors_reach_the_error_callback`・`open_failures_use_the_defined_error_surface`・`cpal_adapter_input_open_reports_typed_surface` 等）、`tests/real_input_e2e.rs` **0 tests**・`tests/virtual_endpoint.rs` **0 tests**（`real-device` feature 未設定で空 compile）、Doc-tests **6 passed** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144990076433) |
| verify | windows-latest | `check-full`/`build-full`/`test-full` でネイティブ compile/link。lib unittests **91 passed**（ubuntu/macOS 共通分に加え、`wasapi_input::tests` 28 件 — `handle_packet_*`・`position_tracker_*`・`map_win_error_maps_audclnt_codes_per_context`・`rt_wasapi_packet_path_allocates_nothing` 等）、`mock_backend` **4 passed**、`mock_input_backend` **13 passed**、`real_input_e2e` **0 tests**、`virtual_endpoint` **0 tests**、Doc-tests **6 passed** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144990076511) |
| verify-macos | macos-latest | `check-full`/`build-full`/`test-full` で CoreAudio/cpal backend を compile/link。lib unittests **63 passed**（`wasapi_input` は `cfg(windows)` で非含有）、`mock_backend` **4 passed**、`mock_input_backend` **13 passed**、`real_input_e2e` **0 tests**、`virtual_endpoint` **0 tests**、Doc-tests **6 passed** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144990076033) |
| rt-verify | ubuntu-latest | `mise run test-rt`（`cargo test --workspace rt_`）で audio-device lib の `rt_input_callback_path_allocates_nothing`・`rt_output_callback_path_allocates_nothing` **2 passed / 61 filtered**、`mock_input_backend` の `rt_input_callback_handoff_allocates_nothing`・`rt_input_callback_queue_pressure_stays_bounded` **2 passed / 11 filtered**。Windows 固有の `rt_wasapi_packet_path_allocates_nothing` は verify windows の通常 unit test 内で pass | [job](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144990076451) |
| msrv-verify | ubuntu-latest (rust@1.89.0) | 対象は `ofx`/`ui-test`/`observability`/`io` 系の crate set。**audio-device の MSRV 検証 lane は存在しない**（NotRun。CI pin は rust 1.99.0、workspace `rust-version = "1.89"`） | [job](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144990076588) |
| ci-summary | ubuntu-latest | `EXPECTED_SHA` = event sha = workflow sha = `f8d6d7e5`。17 lane group 全て success、verdict=`PASS` | [job](https://github.com/scarecrow173/ruviform/actions/runs/47318050683/job/144995504272) |

補足: `tests/os_endpoint.rs` は 3 OS とも **46 passed・3 ignored** であった。ignored は `audio_render_timestamp_baseline`・`audio_virtual_endpoint_round_trip`・`midi_virtual_endpoint_loopback` で、いずれも provisioned virtual endpoint を要求する manual opt-in case である。deterministic な oracle/metadata/trace tests は pass している。`tests/virtual_endpoint.rs` は feature gate で 0 tests のままであり、通常 CI で仮想 endpoint の streaming verifier は実行されない。

## 5. 仮想 Endpoint EXT-L3 証拠の選定（#629/#762 gate 解消後）

#629 は 2026-11-25、#762 は 2026-12-04に CLOSED となった。gate は解消済みであり、GitHub-hosted `windows-2025` x64 runner 上で test-signed な `RvfVirtualAudio`/`RvfMidi` driver を毎回 provision し、`virtual-audio-driver-probe.yml` が install→provisioning→endpoint probes→audio stream round-trip→MIDI loopback→os_endpoint wiring→xrun-cases→fault-cases→cleanup を実走する。

### 5.1 採用 run と SHA 系列

| 系列 | run / SHA | 採用理由 |
| --- | --- | --- |
| 主証拠（最新 main に近い既存実走） | `virtual-audio-driver-probe` run [47300558606](https://github.com/scarecrow173/ruviform/actions/runs/47300558606) @ `2962787998372d21ca4d7eadf8cae8f5cb6e27a6`（head branch `test/1118-removal-quiescence-gate`、2026-12-04、conclusion=`success`、artifact `virtual-audio-driver-probe-windows-2025-attempt-1` id `15823748458`） | 作業開始時の候補 `b50dd296` までは `git diff 29627879..b50dd296 -- crates drivers tools .github/workflows/virtual-audio-driver-probe.yml mise.toml Cargo.toml Cargo.lock` がゼロだった。最終候補 `9b9cf71e` では `crates/ruviform-audio-test/src/oracle.rs`・`tests/oracle.rs` の差分が追加されたが、変更は endian repacking oracle 追加と `pcm_assert_transparent_transfer` の内部分解であり、これらの call site は oracle tests のみで `virtual_endpoint.rs`/`os_endpoint.rs` から参照されないことを source inspection で確認した。それでも対象 SHA そのものの run ではない |
| 補助系列（main-ref） | run [47050204797](https://github.com/scarecrow173/ruviform/actions/runs/47050204797) @ `7937f6962e29c20724fcfa288d081b6cf7d12d1d`（head branch `main`、2026-12-03、conclusion=`success`、artifact id `15691654073`） | gate 解消後の main-ref 実走。ただしその後 main に `f00be6fa`・`337b9a17`・`ced89e58`・`0883ab1d`・`d9e1f896` 等の xrun/device-loss/removal 観測変更が入っているため、fault/xrun verdict の系列差を説明する補助証拠として扱う |

重要な区別: 対象 SHA `9b9cf71e` そのものを head_sha とする probe run は存在しない。主証拠 run 47300558606 の SHA は branch SHA `29627879` であり、`9b9cf71e` で追加された oracle 変更は probe target から参照されないことを確認したが、exact-SHA の証拠ではない。SHA が異なることを隠さず、候補 SHA での fresh probe dispatch が必要かどうかは Coordinator 判断事項とする。

### 5.2 provisioning / endpoint / stream-roundtrip stage

run 47300558606 の stage record・artifact の実測値は以下の通りである。

| stage / case | 実測 verdict | 証拠 |
| --- | --- | --- |
| driver install / devnode / endpoint probe | Pass（stage `ok`） | `devnode-create` ok（instance `ROOT\MEDIA\0000`、service `RvfVirtualAudio`）、`endpoint-probe` ok（`endpoints_enumerated=2`・`virtual_candidates=2`・`pair_count=1`、pair は `Ruviform Cable Input (Ruviform Virtual Audio Device)` ↔ `Ruviform Cable Output (Ruviform Virtual Audio Device)`）。test-signed driver は cleanup で driver store と証明書から除去された |
| `stream-roundtrip` stage | Pass（test exit 0） | `cargo test -p ruviform-audio-device --features real-device --test virtual_endpoint -- --ignored --test-threads=1` が **7 passed / 0 failed**。`render_capture_round_trip`・`ruviform_channel_width_contract`・fault/xrun harness test が実行された。stage summary は `verdict=no-verdict-line` と記録するが、test exit=0 と各 test ok を artifact log で確認した |
| format / channel contract | Pass | `render`/`capture` とも 48,000 Hz・Stereo・F32。`rf1029_channel_width_observation` は result=`Pass`・detail=`independent-left-right-content-preserved`、captured frames=157,920、L/440 ratio=0.954457、R/880 ratio=0.993536、min target=0.25・separation=4 を満たした |
| `os-endpoint-wiring` audio leg | Pass | `audio_virtual_endpoint_round_trip` が 1 passed。run metadata `rf629.audio.virtual-endpoint.render-capture` は requirement=`required`・level=`ext-l3`・environment_kind=`virtual-os-endpoint`・result=`pass`・oracle=`marker-rms-contract-v1`。artifact path `os-endpoint-run-metadata-windows-2025/run-metadata-rf629-audio-virtual-endpoint-render-capture.json` |
| PCM round-trip / independent oracle | Pass | oracle level observed RMS=0.01156・expected RMS≈0.01155・ratio=1.002。`in_cb=329 out_cb=332 in_frames=157920 out_frames=158976 in_err=0 out_err=0 capture_stored=157920 overflow=0 lock_failures=0` |
| clock domain / timestamp / frame_position | Pass（既知リスク併記） | input/output とも `ClockDomainId(2)`。input は `capture_some=329/329`・`frame_position_some=329/329`・`input_xruns=0`・`input_discontinuities=0`・`input_invalidated=0`。timestamp は input/output とも raw regressions=0・effective regressions=0。`epoch_resets=1` は input/output 双方で観測され、epoch boundary 後の系列として oracle は Pass。既知リスクとして rf#1118 を後述する |
| latency 観測 | Pass（観測） | input event log で `capture_latency_ns` が各 callback に記録され、代表値は約 10.0–10.1 ms（最初の callback は 10.1441 ms、以降多くは約 10.06–10.08 ms）。output event log では `playback_lead_ns` が約 31.9 ms 中心に記録された。`render_capture_round_trip` の latency record/lifecycle oracle を含む test が pass したが、集計済み min/max/mean の単一 summary は artifact に出力されていない |
| stop → query → restart → stop lifecycle | Pass | `render_capture_round_trip ... ok`。この test の oracle は module contract どおり timestamp monotonicity、frame_position continuity、latency records、error counters、stop→query→restart→stop lifecycle を含む。artifact の test exit=0 をもって Pass と記録する |
| cleanup | Pass | cleanup stage ok（`primitive_status=ok`、leftovers=0、errors=0。`RvfVirtualAudio` driver package と test certificate を削除） |

### 5.3 fault-cases / xrun-cases の実測 verdict

| case | run 47300558606 @ `29627879` | main-ref run 47050204797 @ `7937f696` | 判定メモ |
| --- | --- | --- | --- |
| `permission_denial_audio` | **Pass** — `capture-open-error_permission_denied`、restore 後に `Ruviform Cable Output` を re-enumerate、clean open-start-stop、callbacks=39。detail=`os-consent-deny-mapped-exactly-and-allow-restored` | **Pass**（同じ detail） | OS consent deny の typed error 写像と復旧後 reopen が仮想 endpoint で実測された |
| `xrun_probe` | **Pass** — `stall_ms_900`・`in_xruns_1`・`pre_stall_xruns_0`・`out_xruns_0`・`discontinuities_2`・`forward_gaps_1`・`max_gap_frames_42624`・`invalidated_0`・`errors_3`・`in_callbacks_210`・`out_callbacks_302`。detail=`capture-xrun-observed-after-stall` | **Unsupported** — `xruns_0`、detail=`bounded-starvation-produced-no-xrun;current-adapter-contract-limits-observation` | 系列差あり。`7937f696` 後に xrun/device-loss 観測変更（`f00be6fa`・`337b9a17`・`ced89e58` 等）が入った。47300558606 系列は最終候補 `9b9cf71e` と exact-SHA ではないが、追加差分が probe target 未使用の oracle 変更に限定されるため現行に最も近い既存証拠として Pass を記録する。系列差自体を隠さない |
| `device_loss_audio` | **Unsupported/NotRun** — raw harness line は `result=unsupported`・detail=`typed-invalidation-not-surfaced;recovery_observation_restore-signal-missing`、observed=`invalidated_0;control_error_kind_0;discontinuities_0;recovery_recovery-failed`。removal quiescence gate では weak terminal は観測されたが lifecycle evidence が欠け、`quiescence_timeout` で recreate が blocked となり、summary/normalized record は `result=NotRun`・detail=`removal-wait-quiescence_timeout; recreate-not-run; original=...typed-invalidation-not-surfaced...` | **Unsupported** — detail=`typed-invalidation-not-surfaced;recovery_observation_no-input-devices-on-this-host`（stimulus=`remove-recreate`） | typed invalidation はいずれの系列でも surface していない。device loss/reconnect を Pass にしない。adapter/product 欠陥か仮想 driver の再現限界かの closeout 判断は行わない |
| `midi_device_loss_observation` | **NotRun** — removal wait timeout のため recovery-not-run。before=True/0・during=False/0・after=False/0 | **Pass（観測限定）** — disappearance は観測されたが reappearance は bounded recovery で未観測という detail | MIDI 側の新規採点は本 slice の対象外。audio device loss の文脈でのみ併記する |
| `xrun-cases` / `capture-overflow-drop-input` | **Fail** — detail=`positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero`。injection applied=true だが trigger_status=`blocked-by-non-notification-allocation`。oracle typed_xruns=0・clock_discontinuities=0・forward_frame_position_gaps=0・sample_gap_detected=false | **Fail**（同じ positive oracle 未達） | xrun-cases stage は `status=error`。仮想 driver の non-notification allocation が trigger を阻害したことが artifact に記録されている。**2026-12-05 追記（rf#1186）:** この Fail は製品欠陥ではなく公開契約上の再現限界（NN2/NN3）と確定し、正式 Unsupported へ再分類された。exact-SHA 主証拠は branch `fix/1186-xrun-positive-injection` の run [47454491202](https://github.com/scarecrow173/ruviform/actions/runs/47454491202) @ `9c9860f28c66af0930035c3f421607c2116d3731`（artifact id `15904860223`、case verdict=Unsupported、trigger_status・raw oracle counter 不変、negative Pass・`xrun_probe` Pass 非退行）。根拠と代替観測・残リスクは `evidence/rf1186/positive-xrun-injection.md`。ここに記録の 47300558606/47050204797 の Fail は当時の系列 evidence として保持し、fresh run と混ぜない |
| `xrun-cases` / `capture-content-gap-input-negative` | **Pass** — detail=`sample-gap-without-typed-xrun-or-discontinuity`。trigger_status=`driver-zero-fill-observed`、sample_gap_detected=true、typed_xruns=0・clock_discontinuities=0・forward_frame_position_gaps=0 | **Pass**（同じ negative oracle） | 負例 oracle は両系列で pass。harness_problems=0 |

### 5.4 Clock/timestamp/device-loss の既知リスク（rf#1118 cross-reference）

rf#1118（OPEN: `output timestamp の間欠的 mid-stream backward-then-catch-up`）は、本 report が使うのと同じ virtual audio driver/test/observability 領域を変更中である。run 47300558606 でも baseline/roundtrip の timestamp summaryに `epoch_resets=1` が記録されている。各 runでは epoch boundary 後の effective regressions=0 で oracle は Pass だが、rf#1118 の間欠的既知不具合が残る間は、Clock/timestamp 証拠は run SHA `29627879`・`7937f696` に紐づく per-run 実測として扱い、恒久な保証とはみなさない。rf#1118 系の driver/test 変更で本節の証拠は陳腐化し得る。

## 6. 通常 CI における仮想 endpoint laneの非実行（OS-L1 CI と EXT-L3 probe の区別）

run 47318050683 の通常 CI では、仮想 endpoint streaming verifier は依然として実行されない。

| test target | crate | 通常 CI（全 3 OS `test-full`）での観測 | 実走経路 |
| --- | --- | --- | --- |
| `tests/virtual_endpoint.rs` | `ruviform-audio-device` | **0 tests** — `#![cfg(feature = "real-device")]` で空 compile | `virtual-audio-driver-probe` 内では `--features real-device -- --ignored` で 7 tests 実走。ローカル/manual の canonical 入口は `mise run test-audio-virtual-endpoint` |
| `tests/os_endpoint.rs` の `audio_virtual_endpoint_round_trip` | `ruviform-audio-test` | **ignored** — 3 OS とも `46 passed; 3 ignored` の 3 ignored の 1 件 | `virtual-audio-driver-probe` の `os-endpoint-wiring` stage で 1 passed・metadata result=pass。manual lane は `mise run test-os-endpoint-wiring` |
| `tests/os_endpoint.rs` の `audio_render_timestamp_baseline` | `ruviform-audio-test` | **ignored**（同上） | probe 内で baseline も 1 passed・metadata result=pass |
| `tests/os_endpoint.rs` の `midi_virtual_endpoint_loopback` | `ruviform-audio-test` | **ignored**（MIDI 側。#251 audio の採点対象外） | probe 内では metadata result=pass。ただし test 自体は「name match is a candidate, not proof of a virtual endpoint」の注意を出力する |

したがって、OS-L1 CI job log は「通常 CI では仮想 endpoint streaming を実行しない」ことの証拠であり、EXT-L3 の実測 Pass は manual workflow `virtual-audio-driver-probe` の artifact に由来する。両者を混同しない。

## 7. 非 Windows 実 Backend の実装有無と Unsupported 契約（行5 sanity check）

前回対象 SHA `fc355d5c` から候補 SHA `9b9cf71e` までには、`crates/ruviform-audio-device/src/convert.rs`・`error.rs`・`stream.rs`・`wasapi_input.rs` と `Cargo.toml` に差分がある。主な変化は Windows/WASAPI input の timestamp・frame_position・error/observability 強化と input chunk 処理である。行5の全面改訂はしないが、候補 SHA 時点の current source を確認した限り、非 Windows backend surface の基本契約は以下のままである。

| OS | cpal host | adapter 側の実装 | port 契約上の正直な応答 |
| --- | --- | --- | --- |
| Windows | WASAPI | input は `native_input_route`（`host_name=="WASAPI"`）で `wasapi_input.rs` の WASAPI-native path へ分岐。output は cpal portable | input: `frame_position=Some`・`input_latency()=Ok(Some(...))`・`clock_domain=MONOTONIC`・capture provenance=`Carried`。output: `output_latency()=Ok(None)` |
| macOS | CoreAudio | native input path なし。`native_input_route` は `#[cfg(not(windows))]` で常に false、portable cpal path | `frame_position=None`・`input_latency()=Ok(None)`・`output_latency()=Ok(None)`。`clock_profile("CoreAudio")=MONOTONIC`/capture provenance=`Derived` は audited claim であって実 Device 実測ではない |
| Linux | ALSA（`pipewire-backend` は opt-in） | native input path なし。portable cpal path | `frame_position=None`・`input_latency()=Ok(None)`・`output_latency()=Ok(None)`・`clock_profile("ALSA")=UNKNOWN`（same-clock を証明しない） |

- OS レベルの unsupported gate は存在せず、3 OS で compile/link される。存在しない Device IO を実動作したとは主張しない。
- macOS/Linux の実 InputStream capture・latency・frame_position・duplex・device loss・permission・xrun の実測証拠はない。cpal path の `None`/`Ok(None)` は Unsupported を正直に返す契約応答であり、実測 Pass ではない。
- timeout 契約は port v1 に `open_timeout` を持たない設計であり NotApplicable。実機/manual lane の watchdog とは区別する。

## 8. Feature opt-in の実行範囲

| feature | 内容 | CI 実行範囲 | 実機/手動 lane |
| --- | --- | --- | --- |
| `default`（空） | cpal backend・portable path・wasapi_input（Windows compile） | `verify` 3 OS + `rt-verify` で compile/test 済み（本 report §4） | — |
| `real-device` | `tests/real_input_e2e.rs` と `tests/virtual_endpoint.rs` の `#[ignore]` test を有効化する gate | 通常 CI では実行されない。`test-full` は feature なしで両 target とも 0 tests | `mise run test-audio-real-input` / `lint-audio-real-input` / `test-audio-virtual-endpoint` は opt-in manual lane。`virtual-audio-driver-probe` では実走済み（§5）。実機 Audient iD4 証拠は PR #568/#581 |
| `realtime` | `cpal/realtime` → `audio_thread_priority` | 未踏。どの通常 CI lane も有効化しない | 手動 cargo 経路のみ（専用 mise task なし） |
| `pipewire-backend` | `cpal/pipewire`（Linux PipeWire host） | 未踏。Linux lane は ALSA default のみ | 手動 opt-in（専用 mise task なし） |

## 9. OS×Backend×Device×Case 一覧（実測 Pass / Fail / Unsupported / NotRun / Deferred）

判定語彙は `POLICIES.md` §3。`補助` と付した CI Pass は run 47318050683 @ `f8d6d7e5` の結果であり、対象 SHA `9b9cf71e` 自体の Pass ではない。仮想 EXT-L3 の Pass は run 47300558606 @ `29627879` の結果であり、`9b9cf71e` の追加差分が probe target 未使用の oracle 変更に限定されることを確認した既存証拠だが、対象 SHA を head_sha とする probe run ではない。

### Windows / WASAPI / Audient iD4（実機・過去証拠）

| Case | verdict | 証拠 |
| --- | --- | --- |
| Host/Device 列挙・default input device 解決 | Pass（実機・過去） | PR #568 `test-audio-real-input` 4/4 |
| Format negotiate・非 F32/範囲外の `UnsupportedConfig` 拒否 | Pass（実機・過去） | PR #568 format 拒否 7 行 |
| 実 Capture（open→start→planar callback→stop） | Pass（実機・過去） | PR #568 — 192 callbacks / 84,672 frames、order violations=0 |
| Timestamp・frame_position・clock_domain・latency | Pass（実機・過去） | PR #568/#581・Issue #565。input latency 実効 10.04–10.12 ms、output latency 実効 max≈32.0 ms |
| Error 写像（`permission_denied` parity 含む） | Pass（headless + 実機 error 経路） | PR #581 parity。CI run 47318050683 verify windows 91 tests 内でも `map_win_error_maps_audclnt_codes_per_context` pass |
| Device loss / invalidation | Pass（実機・代替 trigger） | PR #568 — 既定 endpoint 切替で `StreamInvalidated`×2 + `ClockDiscontinuity`×1。物理 USB 抜去の Pass ではない |
| 物理 USB 抜去（`AUDCLNT_E_DEVICE_INVALIDATED`） | **Deferred/NotRun** | 仮想 endpoint の device_loss は typed invalidation を surface できず、物理経路の代替にならない。Owner/Trigger 付き追跡 Issue は open issue 一覧に見つからない |
| 実 OS permission denied の物理/恒久設定での再現 | **Deferred/NotRun** | 仮想 runner 上の OS consent deny/restore は Pass。物理機材・恒久 privacy 状態の実機再現は別環境 |
| 物理 xrun/underrun 誘発 | **Deferred/NotRun** | 実機では観測 0 件。仮想 xrun probe は Pass、deterministic positive injection は公開契約上の再現限界で正式 Unsupported（rf#1186、§5.3）であり、いずれも物理 xrun の保証ではない |

### Windows / WASAPI / CI runner（実 Device なし headless）

| Case | verdict | 証拠 |
| --- | --- | --- |
| Native Build/Link・check-full/build-full・workspace test | Pass（補助。対象 SHA は NotRun） | run 47318050683 verify windows job 144990076511 |
| Mock Input/Output・Device capability/Error/RT headless 回帰 | Pass（補助） | lib 91 + mock_backend 4 + mock_input_backend 13 + doctest 6。rt-verify でも audio-device 2 + mock input 2 |
| 実 Device IO（capture/latency/device loss） | NotRun | `test-audio-real-input` は opt-in manual lane。通常 CI runner の実 device 権限・有無は未検証 |

### Windows / 仮想 Audio Endpoint pair / EXT-L3（`Ruviform Virtual Audio Device`）

| Case | verdict | 証拠 |
| --- | --- | --- |
| endpoint provisioning / OS enumeration / pair discovery | **Pass（実測）** | run 47300558606 endpoint-probe stage ok、pair_count=1、cleanup ok |
| PCM render→capture round-trip（production Host/backend・独立 oracle） | **Pass（実測）** | os-endpoint-wiring audio leg metadata result=pass。RMS ratio=1.002、input capture 実走 in_cb=329/capture_stored=157,920 |
| Format/channel | **Pass（実測）** | render/capture とも 48 kHz Stereo F32。channel width observation result=Pass |
| Clock domain / timestamp / frame_position | **Pass（実測・rf#1118 既知リスク併記）** | input/output ClockDomainId(2)、capture_some=329/329、frame_position_some=329/329、effective regressions=0。`epoch_resets=1` と rf#1118 OPEN を併記 |
| Latency 観測 | **Pass（実測）** | per-callback capture latency 約 10 ms、playback lead 約 31.9 ms を artifact log で観測。集計 summary なし |
| stop/restart lifecycle・安全停止 | **Pass（実測）** | `render_capture_round_trip ... ok`（stop→query→restart→stop oracle を含む）・cleanup stage ok |
| permission denial + recovery | **Pass（実測）** | `permission_denial_audio` result=pass。deny exact mapping + restore 後 re-enumerate + clean open-start-stop |
| device loss / reconnect | **Unsupported/NotRun** | typed invalidation が surface しない。branch raw detail=`typed-invalidation-not-surfaced;recovery_observation_restore-signal-missing`、main-ref detail=`...no-input-devices-on-this-host`。47300558606 では removal quiescence timeout により normalized record は NotRun。closeout 判断は行わない |
| xrun probe（bounded callback stall） | **Pass（実測・現行系列）** | run 47300558606 fault-case `xrun_probe` result=pass、in_xruns=1。main-ref 47050204797 では Unsupported であり系列差あり |
| deterministic positive xrun injection `capture-overflow-drop-input` | **Unsupported（正式・rf#1186）** | non-notification shared-mode capture では notification-completion suppression が契約上成立せず（NN2/NN3）、positive oracle の typed xrun/discontinuity/frame-position gap は検出不能。exact-SHA 主証拠: branch `fix/1186-xrun-positive-injection` run 47454491202 @ `9c9860f2`（case verdict=Unsupported、trigger_status=`blocked-by-non-notification-allocation`、raw oracle counter 全 0 を保持）。旧系列 run 47300558606/47050204797 の Fail は当時の記録として保持。詳細は `evidence/rf1186/positive-xrun-injection.md` |
| deterministic negative xrun injection `capture-content-gap-input-negative` | **Pass（実測）** | sample gap を検出しつつ typed xrun/discontinuity/frame-position gap false positive なし |
| 仮想 driver が再現できない物理 USB 抜去・特定機種 driver・ADC/DAC アナログ遅延 | Deferred/NotRequired（通常必須ではない） | POLICIES.md §2.1 の物理適合性限界。未保証として記録し、追跡 Issue は見つからない |

### macOS / CoreAudio / CI runner

| Case | verdict | 証拠 |
| --- | --- | --- |
| Native Build/Link | Pass（補助。対象 SHA は NotRun） | run 47318050683 verify-macos job 144990076033 |
| Mock/headless・型付きエラー面・clock_profile・RT | Pass（補助） | lib 63 + mock_backend 4 + mock_input_backend 13 + doctest 6 |
| 実 InputStream capture・timestamp 実測・frame_position | **NotRun** | macOS 実機 lane なし。cpal path の `frame_position=None` は正直応答で実測ではない |
| `input_latency()`/`output_latency()` 実値 | Unsupported（契約上 `Ok(None)`）+ 実測 NotRun | cpal portable path は latency query を持たない |
| same-clock duplex 実測 | NotRun | unit/headless 契約のみ。実 stream duplex 観測なし |
| device loss・permission denied・xrun 実機 | NotRun/Deferred | macOS 実機 session 未実施 |

### Linux / ALSA（+ opt-in PipeWire）/ CI runner

| Case | verdict | 証拠 |
| --- | --- | --- |
| Native Build/Link | Pass（補助。対象 SHA は NotRun） | run 47318050683 verify ubuntu job 144990076433 |
| Mock/headless・型付きエラー面・clock_profile・RT | Pass（補助） | lib 63 + mock_backend 4 + mock_input_backend 13 + doctest 6・rt-verify |
| PipeWire backend（`pipewire-backend` feature） | NotRun | opt-in feature・CI 未踏・`libpipewire-0.3-dev` 必要 |
| PulseAudio/JACK host | Unsupported（adapter 未公開） | `ruviform-audio-device` の公開 surface に経路が存在しない |
| 実 InputStream capture・latency・duplex・device loss・permission・xrun | **NotRun/Deferred** | Linux 実機 lane なし。ALSA runner には音声 device がない |

### 横断

| Case | verdict | 証拠/理由 |
| --- | --- | --- |
| 対象 SHA `9b9cf71e` の Full CI（3 OS Build/Link + headless 回帰） | **NotRun（Pending）** | completed `ci`/`daily-ci` run が存在しない。run 47318050683 @ `f8d6d7e5` + `ruviform-audio-device` 差分ゼロを補助証拠として併記するが、`ruviform-audio-test` oracle 追加は未カバーであり Pass に繰り上げない |
| 対象 SHA `9b9cf71e` を head_sha とする virtual-audio-driver-probe | **NotRun** | completed run は存在しない。run 47300558606 @ `29627879` は最新に近い既存証拠だが exact-SHA ではない。fresh probe dispatch は本 slice では実施せず Coordinator 判断事項 |
| audio-device MSRV（rust 1.89） | NotRun | `msrv-verify` の対象外 |
| `realtime` feature | NotRun | opt-in・CI lane なし・専用 mise task なし |
| 物理 fault 追跡 Issue | 不在 | open issue 検索で物理 USB 抜去・実 OS permission denied・物理 xrun/underrun を Owner/Trigger 付きで追跡する専用 Issue は見つからなかった。新規起票は本 slice の権限外 |
| SV 固有の録音/Frame 相関受入 | 対象外（委譲） | synvelis#115/#117・Issue #315。ruviform #251 の OS-L1/EXT-L3 証拠の範囲外 |

## 10. 実機証拠の引用（CI/probe 証拠との区別）

以下は opt-in manual lane（`mise run test-audio-real-input`、feature `real-device`）の過去実機証拠であり、通常 CI や virtual-audio-driver-probe では実走しない。仮想 endpoint の Pass と混同しない。

| PR | merge commit | 実機環境 | 結果 |
| --- | --- | --- | --- |
| [#568](https://github.com/scarecrow173/ruviform/pull/568) | `68accdc7`（2026-11-11） | Windows 11 x64・Audient iD4・WASAPI・44.1 kHz F32 Stereo・`Analogue 1/2` | `test-audio-real-input` 4/4 Pass。capture 192 callbacks/84,672 frames、order violations=0、input latency 実効 10.04–10.12 ms、domain一致、format 拒否。device loss は既定 endpoint 切替による代替 trigger |
| [#581](https://github.com/scarecrow173/ruviform/pull/581) | `2db36a54`（2026-11-12） | 同上 | `test-audio-real-input` 5/5 Pass。`E_ACCESSDENIED`→`Backend("permission_denied")` parity。実効 output latency min=0/max≈32.0 ms/mean≈30.9 ms、errors=0、xrun=0 |

## 11. 判定まとめ

- **対象 SHA `9b9cf71e` の OS-L1 統合検証は NotRun（Pending）。** 直近 run 47318050683 @ `f8d6d7e5` は ci-summary verdict=PASS で、`ruviform-audio-device` 実装コード差分はゼロだが、`ruviform-audio-test` oracle 追加を含む exact-SHA ではないため対象 SHA の Pass には繰り上げない。
- **行4/行7の補助証拠:** run 47318050683 の job log 実測で、Windows/ubuntu/macOS の Native Build/Link、mock input/output、capability/error/timeout 設計、RT headless 回帰、Doc-tests を確認した。macOS/Linux の実機 IO は引き続き NotRun/Deferred。
- **行1/行6の仮想 EXT-L3 gate は解消済み。** #629/#762 は CLOSED であり、provisioned GitHub-hosted windows-2025 runner 上で仮想 endpoint の実走証拠が存在する。PCM round-trip、format/channel、clock/timestamp/frame_position、latency 観測、stop/restart lifecycle、permission denial+recovery、endpoint provisioning、cleanup は run 47300558606 で Pass を実測した。ただし対象 SHA `9b9cf71e` を head_sha とする probe run ではなく、追加 oracle 変更が probe target 未使用であることを確認した SHA `29627879` の証拠である。
- **device_loss/reconnect は Pass にしない。** typed invalidation が surface せず、raw detail は `typed-invalidation-not-surfaced`、recovery observation は `restore-signal-missing`/`no-input-devices-on-this-host` 系。run 47300558606 では removal quiescence timeout により normalized verdict は NotRun。adapter/product 欠陥か仮想 driver の再現限界かの判断は closeout audit/Coordinator に残す。
- **xrun は case 別に分ける。** bounded stall 後の `xrun_probe` は現行系列で Pass（in_xruns=1）。deterministic positive injection `capture-overflow-drop-input` は rf#1186 で正式 Unsupported へ再分類された（non-notification allocation が公開契約上の限界であることを exact-SHA run 47454491202 で確認。Pass への繰り上げではなく、代替観測と残リスクは `evidence/rf1186/positive-xrun-injection.md`）。negative injection `capture-content-gap-input-negative` は fresh run でも Pass（false positive なし）を維持。main-ref `7937f696` では xrun_probe が Unsupported だった系列差を併記する。
- **物理 fault と macOS/Linux 実機は Deferred/NotRun を維持。** 物理 USB 抜去、実 OS permission denied の物理再現、物理 xrun/underrun、macOS/Linux 実機測定を Pass にしない。Owner/Trigger 付きの物理 fault 追跡 Issue は見つからない。
- **rf#1118 は OPEN の既知リスク。** Clock/timestamp/device-loss 証拠は run SHA 付きの per-run 実測として扱い、rf#1118 系の今後の変更で陳腐化し得る。
- **Issue #251 の close 可否は判断しない。** 残る統合判断は、(a) 対象 SHA `9b9cf71e` の必須 CI 完了、(b) 候補 SHA での fresh virtual-audio-driver-probe dispatch の要否、(c) device_loss/reconnect の closeout 分類、(d) 物理 fault 追跡 Issue の要否、(e) macOS/Linux 実機測定、(f) Consumer 側受入である。
