# RF251 Audio Input OS-L1 / Virtual EXT-L3 証拠照合 report — Issue #251

- Issue: https://github.com/scarecrow173/ruviform/issues/251
- close target SHA（2026-12-05 最終確認時点の `origin/main`）: `543dced72218c93df510896a618024fe4eb80748`
- production pin revision lineage: `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` → `543dced7`（`crates/` diff zero）
- probe chain: `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce` → `543dced7`（measurement surface diff zero。topology 上の ancestor ではない点を後述）
- 収集日: 2026-12-05
- 作業 branch: `docs/251-closeout-evidence-refresh`
- 本 slice の範囲: Issue #251 の evidence/bookkeeping refresh。rf#1186/rf#1191 formal classification、run 47501354810、close target SHA policy、AC row disposition、close-readiness recommendation を記録する。コード変更なし・CI 増設なし・workflow dispatch/rerun なし。GitHub 上の受入チェックボックス更新、Issue comment、close/open 判定は行わない。
- 正本の語彙: `POLICIES.md` §3（Required/Deferred/NotApplicable と Pass/Fail/NotRun/Unsupported の分離）、§5（exact-SHA CI 未実行を Pass にしない）。

## 1. close target SHA の exact-SHA 状態（最重要の正直な記録）

**close target SHA `543dced72218c93df510896a618024fe4eb80748` を `head_sha` とする completed run は、2026-12-05 最終確認時点で 0 件である。**

- 独立照合: `gh api repos/scarecrow173/ruviform/actions/runs?head_sha=543dced72218c93df510896a618024fe4eb80748&per_page=100` は `total_count=0`。`gh run list --commit 543dced72218c93df510896a618024fe4eb80748 --limit 50` でも run は返らなかった。
- したがって `543dced7` exact-SHA の 3OS OS-L1 Full CI、Daily CI、virtual-audio-driver-probe はいずれも **NotRun** である。Daily CI は継続的に main を追跡する仕組みだが、この SHA に対する completed evidence はまだない。Pending/in_progress/queued の证据を Pass にしない。
- CI run [47470270457](https://github.com/scarecrow173/ruviform/actions/runs/47470270457) と Daily CI run [47470243703](https://github.com/scarecrow173/ruviform/actions/runs/47470243703) は pin revision `8ed7cd7d` に対する exact-SHA success evidence である。後述の zero diff chain により `543dced7` の production Rust crate が同一内容であることを示す補助证据であり、`543dced7` exact-SHA Pass へ繰り上げない。
- probe run [47501354810](https://github.com/scarecrow173/ruviform/actions/runs/47501354810) は probe SHA `413f8a3a` に対する exact-SHA EXT-L3 evidence である。後述の measurement surface zero diff chain により `543dced7` でも probe が使う面が同一内容であることを示す補助证据であり、`543dced7` exact-SHA probe Pass へ繰り上げない。
- 本 report は documentation refresh であり、Coordinator policy により exact-SHA CI on `543dced7` が Daily-CI tracked NotRun でも documentation を block しない。ただし evidence 上の NotRun を Pass にしない。

## 2. close target SHA policy の独立検証（chain evidence）

### 2.1 commit / ancestry fact

| 検証 | 観測 |
| --- | --- |
| 作業 head / `origin/main` | ともに `543dced72218c93df510896a618024fe4eb80748` |
| `8ed7cd7d` commit | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677`、parent `eaf11aabbf8f756d8fe8fa827f5a6589bdd795db`、subject `test(io-wav): WAV round-trip へ独立 PCM oracle を接続 (Refs #1171) (#1194)` |
| `413f8a3a` commit | `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce`、parent `3028264353d096d886ad2df8aeeb5c6d7c8c80c8`、subject `test(driver): preserve device-loss recovery fallback (rf#1191)` |
| `543dced7` commit | `543dced72218c93df510896a618024fe4eb80748`、parent `16844674fa2b740c1525cbb0529e73d7f223f785`、subject `test(driver): evaluate device-loss eject invalidation path (rf#1191) (#1196)` |
| `git merge-base --is-ancestor 8ed7cd7d 543dced7` | exit 0。`8ed7cd7d` は `543dced7` の ancestor |
| `git merge-base --is-ancestor 413f8a3a 543dced7` | exit 1。`413f8a3a` は topology 上の ancestor ではない。PR #1196 は squash 系の main commit なので、probe chain は ancestry ではなく content equality chain として扱う |
| `git merge-base 8ed7cd7d 543dced7` | `8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` |

`git log --oneline --reverse 8ed7cd7d..543dced7` の対象 commit は `46d2d1a6`（consumer-verify）、`4ae20a36` / `ba59dbee`（rf1171 docs）、`16844674`（legacy browser/showcase 撤去）、`543dced7`（rf#1191 squash merge）である。

### 2.2 zero diff chain

| 検証コマンド | 観測 |
| --- | --- |
| `git diff --name-only 8ed7cd7d..543dced7 -- crates/` | 0 件。production Rust crate lineage は `8ed7cd7d` exact-SHA CI の対象内容と同一 |
| `git diff --name-only 413f8a3a..543dced7 -- crates/ drivers/ tools/ .github/workflows/virtual-audio-driver-probe.yml` | 0 件。rf#1191 probe measurement surface は probe SHA と同一内容 |
| `git diff --name-only 413f8a3a..543dced7 -- mise.ci.toml mise.ci.lock Cargo.toml Cargo.lock` | 0 件。CI Rust pin・Cargo dependency surface は同一 |
| `mise.toml` の audio probe task block 比較 | `test-audio-virtual-endpoint` / `test-os-endpoint-wiring` / `test-os-endpoint-midi-e2e` の block は `413f8a3a` と `543dced7` で byte equality（hash 先頭は順に `43afd051210f` / `258148b65a5b` / `91a56205ce55`） |

### 2.3 measurement surface 外差分の正直な扱い

`413f8a3a..543dced7` には measurement surface 外の差分がある。主なものは `.github/workflows/ci.yml`、`.github/workflows/consumer-verify.yml`、`ci/consumer-verify/tests/consumer-verify-yml-contract.test.mjs`、`ci/daily/tests/ci-yml-contract.test.mjs`、rf1171/rf281/rf465 docs/evidence、`mise.toml`、legacy `ui/browser-test`・`ui/showcase` 撤去である。`8ed7cd7d..543dced7` ではこれに加えて `.github/workflows/virtual-audio-driver-probe.yml`、`drivers/rvf-virtual-audio/common.cpp`、`tools/testsigned-driver/`、`tools/virtual-audio-driver/Invoke-FaultCases.ps1` 自体の rf#1191 変更が含まれるが、これらは probe SHA `413f8a3a` ですでに入っており、`413f8a3a..543dced7` では zero である。

`mise.toml` の `413f8a3a..543dced7` diff は legacy UI showcase/browser-test install/check/test/build task の削除と `setup-ui` の説明・依存数更新である。probe workflow が直接呼ぶ `test-audio-virtual-endpoint`、canonical lane として参照する `test-os-endpoint-wiring` / `test-os-endpoint-midi-e2e`、CI Rust pin (`mise.ci.toml` / `mise.ci.lock`) は変更されていない。したがって本 report は全 `.github/workflows/` や全設定ファイルが zero とは書かず、**測定面を限定した content equality chain**として記録する。`ci.yml`/`consumer-verify.yml` の差分は OS-L1 Full CI / consumer verification の意味には関係するが、`virtual-audio-driver-probe.yml` と probe が使う driver/tools/crate/Rust pin の内容には入らない。

## 3. OS-L1 CI 証拠（pin revision `8ed7cd7d` exact-SHA）

| 項目 | 値 |
| --- | --- |
| Full CI run | [47470270457](https://github.com/scarecrow173/ruviform/actions/runs/47470270457) — `ci` / workflow_dispatch / 2026-12-05T02:54:48Z / conclusion=`success` / headSha=`8ed7cd7dd8e5e42eb43fe9bc280ed77f1eabd677` |
| Daily CI run | [47470243703](https://github.com/scarecrow173/ruviform/actions/runs/47470243703) — `daily-ci` / schedule / conclusion=`success` / headSha=`8ed7cd7d` |
| ci-summary | job [145519781564](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145519781564) — 17 lane group すべて result=`success`/verdict=`Pass`、22 checkout leg すべて sha=`8ed7cd7d` で verdict=`Pass`、artifact `ci-summary-report-attempt-1` id `15911811543` |
| 判定 | pin revision exact-SHA Pass。`crates/` zero diff chain の片側として使う。close target `543dced7` exact-SHA Pass ではない |

### 3.1 audio-device 関連 job log 実測

| job | OS | audio-device 関連の観測 | job URL |
| --- | --- | --- | --- |
| verify | ubuntu-latest | `ruviform-audio-device` lib unittests **63 passed**、`tests/mock_backend.rs` **4 passed**、`tests/mock_input_backend.rs` **13 passed**、`real_input_e2e` / `virtual_endpoint` は feature gate で **0 tests**、Doc-tests **6 passed**。`mock_input_backend` には RT handoff/queue pressure、same-clock correlation、scripted errors、typed surface が含まれる | [job](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890464) |
| verify | windows-latest | native compile/link。lib unittests **91 passed**（WASAPI input/position/error mapping/RT packet pathを含む）、`mock_backend` **4 passed**、`mock_input_backend` **13 passed**、`real_input_e2e` / `virtual_endpoint` **0 tests**、Doc-tests **6 passed** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890466) |
| verify-macos | macos-latest | CoreAudio/cpal backend compile/link。lib unittests **63 passed**、`mock_backend` **4 passed**、`mock_input_backend` **13 passed**、`real_input_e2e` / `virtual_endpoint` **0 tests**、Doc-tests **6 passed** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890545) |
| rt-verify | ubuntu-latest | `rt_input_callback_path_allocates_nothing`・`rt_output_callback_path_allocates_nothing` **2 passed / 61 filtered**、mock input の `rt_input_callback_handoff_allocates_nothing`・`rt_input_callback_queue_pressure_stays_bounded` **2 passed / 11 filtered** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890269) |
| msrv-verify | ubuntu-latest (rust 1.89) | job success だが対象 crate set に audio-device は含まれない。audio-device MSRV は **NotRun** | [job](https://github.com/scarecrow173/ruviform/actions/runs/47470270457/job/145516890407) |

`tests/os_endpoint.rs` は 3 OS とも **46 passed・3 ignored** で、ignored は `audio_render_timestamp_baseline`・`audio_virtual_endpoint_round_trip`・`midi_virtual_endpoint_loopback` である。通常 CI は deterministic tests を検証するが、provisioned virtual endpoint streaming は実行しない。EXT-L3 の Pass は通常 CI ではなく manual workflow `virtual-audio-driver-probe` の artifact に由来する。

## 4. rf#1191 fresh EXT-L3 run / artifact の evidence chain

### 4.1 run / artifact metadata

| 項目 | 独立照合した値 |
| --- | --- |
| run | [47501354810](https://github.com/scarecrow173/ruviform/actions/runs/47501354810) |
| workflow / event | `virtual-audio-driver-probe` / `workflow_dispatch` |
| status / conclusion / attempt | `completed` / `success` / 1（job conclusion と case verdict は区別する） |
| head branch / head SHA | `fix/1191-device-loss-typed-invalidation` / `413f8a3a3a2c92b7833b28395f1d8239fb2b57ce` |
| job | `vaudio-probe (windows-2025)` job id `145615883491`、runner `GitHub Actions 1000010451`、conclusion=`success`、2026-12-05T08:53:07Z–09:00:53Z |
| artifact | `virtual-audio-driver-probe-windows-2025-attempt-1`、artifact id `15924584135`、size 14,454,591 bytes、expired=false、expires_at `2027-01-04T09:00:44Z` |
| artifact 照合方法 | zip を取得し、大規模 ETL/XML は展開せず、`fault-cases-results-windows-2025.json`、device-loss raw result/stimulus/removal-wait、xrun case JSON、run metadata、stage summary の必要行だけを参照した |

### 4.2 artifact raw verdict/detail の transcription

| capability / case | verdict | artifact raw detail |
| --- | --- | --- |
| endpoint provisioning / enumeration / pair discovery | Pass | stage `endpoint-probe` status=`ok`、endpoints=2、virtual candidates=2、pair_count=1、pair=`Ruviform Cable Input` ↔ `Ruviform Cable Output` |
| PCM render→capture round-trip | Pass | metadata `rf629.audio.virtual-endpoint.render-capture` は requirement=`required`、level=`ext-l3`、environment_kind=`virtual-os-endpoint`、result=`pass`、oracle=`marker-rms-contract-v1`、48 kHz in/out。stage `stream-roundtrip` test_exit=0、`os-endpoint-wiring` audio=pass。rf#1191 evidence の stereo preserve oracle は captured_frames=157,920、left/right content preserved |
| permission denial + bounded recovery | Pass | raw `case=permission_denial_audio result=pass ... capture-open-error_permission_denied ... recovery_re-enumerated-device ... clean-open-start-stop ... callbacks_39 detail=os-consent-deny-mapped-exactly-and-allow-restored` |
| bounded stall xrun probe | Pass | raw `case=xrun_probe result=pass ... stall_ms_900 ... in_xruns_1 ... forward_gaps_1 ... in_callbacks_211 ... out_callbacks_302 detail=capture-xrun-observed-after-stall` |
| open-stream typed invalidation | **正式 Unsupported** | raw `case=device_loss_audio result=unsupported expected=streaminvalidated-or-control-device-not-found+reopen observed=invalidated_0;-control_error_kind_0;-discontinuities_0;-recovery_re-enumerated-device...;-clean-open-start-stop;-callbacks_38 detail=typed-invalidation-not-surfaced`。controller detail=`stimulus=remove-recreate; eject_precheck=cr23-veto6; typed-invalidation-not-surfaced` |
| device recreation + endpoint re-enumeration + manual clean reopen | **Pass（open-stream invalidationとは別 capability）** | 同一 device-loss artifact で removal gate `verdict=gate_satisfied`・`lifecycle=satisfied`、timeout expired=false、recreate success、manual clean open/start/stop、callbacks=38。自動/透過復旧ではない |
| positive overflow `capture-overflow-drop-input` | **正式 Unsupported（rf#1186 lineage）** | case result=`Unsupported`、detail=`unsupported-positive-overflow-non-notification-allocation;original=positive-oracle-not-met:typed-xrun-missing;clock-discontinuity-missing;forward-frame-position-gap-missing;max-forward-gap-zero`。trigger_status=`blocked-by-non-notification-allocation`、oracle typed_xruns/discontinuities/forward gaps/max gap は全て 0、sample_gap=false、backend_errors=0 |
| negative injection `capture-content-gap-input-negative` | Pass | case result=`Pass`、detail=`sample-gap-without-typed-xrun-or-discontinuity`、trigger_status=`driver-zero-fill-observed`、sample_gap=true、typed false positive なし |
| cleanup | Pass | cleanup stage status=`ok`、primitive_status=ok、leftovers=0、errors=0 |

### 4.3 device-loss classification の分離

open-stream typed invalidation は正式 Unsupported である。fresh artifact では eject precheck が `CR_REMOVE_VETOED/PNP_VetoDevice`（configret=23、veto type=6）で拒否され、remove/recreate fallback が実際の stimulus になった。original live stream は close まで invalidated=0、control error kind=0、nonzero HRESULT=0、endpoint active のままで、OS error fact が stream へ届かなかった。adapter は recovery-time transient stream で `0x88890004` を `StreamInvalidated` に写したため、mapping capability の傍証はあるが、original live stream の typed invalidation evidence には使わない。

device recreation + endpoint re-enumeration + manual clean reopen は Pass である。これは「既存 stream が open のまま自動復旧する」能力でも、「typed invalidation が surface した」证据でもない。復旧・安全停止の評価では、手動 reopen を伴う bounded recovery capability としてだけ使う。

### 4.4 positive overflow xrun の formal classification

`capture-overflow-drop-input` は rf#1186 lineage どおり正式 Unsupported である。run 47300558606 / 47050204797 に残る旧 `Fail` 表現は当時の raw observation であり、現行 classification ではない。現行 classification の exact-SHA 主証拠は rf#1186 run [47454491202](https://github.com/scarecrow173/ruviform/actions/runs/47454491202) @ `9c9860f2`、artifact id `15904860223`、さらに rf#1191 fresh run 47501354810 @ `413f8a3a` でも同じ Unsupported verdict・trigger_status・raw oracle counter を確認した。bounded stall xrun probe Pass・negative injection Pass は別 capability であり混同しない。詳細は `evidence/rf1186/positive-xrun-injection.md`。

## 5. 通常 CI / Feature opt-in / 非 Windows backend contract

### 5.1 Feature opt-in

| feature | 内容 | 通常 CI での実行範囲 | manual/probe lane |
| --- | --- | --- | --- |
| `default`（空） | cpal backend・portable path・WASAPI input（Windows compile） | run 47470270457 の verify 3 OS + rt-verify で compile/test | — |
| `real-device` | `tests/real_input_e2e.rs`・`tests/virtual_endpoint.rs` の ignored test gate | feature なしでは両 target 0 tests | `mise run test-audio-real-input` / `lint-audio-real-input` / `test-audio-virtual-endpoint`、probe workflow |
| `realtime` | `cpal/realtime` → `audio_thread_priority` | 通常 CI 未踏 | 専用 mise task なし。NotRun |
| `pipewire-backend` | `cpal/pipewire` | 通常 CI 未踏。Linux lane は ALSA default | 専用 mise task なし。NotRun |

### 5.2 非 Windows backend の実装有無と Unsupported contract

| OS | cpal host | adapter 側の実装 | port contract 上の正直な応答 |
| --- | --- | --- | --- |
| Windows | WASAPI | input は `native_input_route` で WASAPI native path、output は cpal portable | input: `frame_position=Some`・`input_latency()=Ok(Some(...))`・clock domain/capture provenance を提供。output latency は `Ok(None)` |
| macOS | CoreAudio | native input path なし。portable cpal path | `frame_position=None`・`input_latency()=Ok(None)`・`output_latency()=Ok(None)`。実 Device 実測ではない |
| Linux | ALSA（PipeWireは opt-in） | native input path なし。portable cpal path | `frame_position=None`・`input_latency()=Ok(None)`・`output_latency()=Ok(None)`・same-clock未証明 |

macOS/Linux の実 InputStream capture、latency、frame_position、duplex、device loss、permission、xrun の実測 evidence はない。`None`/`Ok(None)` は Unsupported を正直に返す契約応答であり、実測 Pass ではない。存在しない Device IO を実動作したとは主張しない。timeout contract は port v1 に `open_timeout` を持たない設計であり NotApplicable。manual lane watchdog とは区別する。

## 6. OS×Backend×Device×Case matrix

`補助` と付した CI Pass は pin revision `8ed7cd7d` exact-SHA run と zero diff chain に基づく。close target `543dced7` exact-SHA の Pass ではない。仮想 EXT-L3 Pass は probe SHA `413f8a3a` exact-SHA run と measurement surface zero diff chain に基づく。

### Windows / WASAPI / Audient iD4（実機・過去証拠）

| Case | verdict | 証拠 |
| --- | --- | --- |
| Host/Device 列挙・default input device 解決 | Pass（実機・過去） | PR #568 `test-audio-real-input` 4/4 |
| Format negotiate・非 F32/範囲外の `UnsupportedConfig` 拒否 | Pass（実機・過去） | PR #568 format 拒否 |
| 実 Capture（open→start→planar callback→stop） | Pass（実機・過去） | PR #568 — 192 callbacks / 84,672 frames、order violations=0 |
| Timestamp・frame_position・clock_domain・latency | Pass（実機・過去） | PR #568/#581・Issue #565。input latency 実効 10.04–10.12 ms、output latency 実効 max≈32.0 ms |
| Error 写像（`permission_denied` parity 含む） | Pass（headless + 実機 error 経路） | PR #581 parity。run 47470270457 verify windows 91 tests 内でも error mapping を含む |
| Device loss / invalidation（既定 endpoint 切替） | Pass（実機・代替 trigger） | PR #568。物理 USB 抜去の Pass ではない |
| 物理 USB 抜去 | Deferred/NotRun | 仮想 endpoint の open-stream typed invalidation は正式 Unsupported。物理経路の代替にしない |
| 実 OS permission denied の物理/恒久設定再現 | Deferred/NotRun | 仮想 runner 上の OS consent deny/restore は Pass。物理機材・恒久 privacy 状態は別環境 |
| 物理 xrun/underrun 誘発 | Deferred/NotRun | 実機では観測 0 件。仮想 xrun probe Pass/positive injection Unsupported は物理 xrun 保証ではない |

### Windows / WASAPI / CI runner（実 Device なし headless）

| Case | verdict | 証拠 |
| --- | --- | --- |
| Native Build/Link・check/build/test | Pass（補助。`543dced7` exact-SHAはNotRun） | run 47470270457 verify windows job 145516890466 + `crates/` zero diff chain |
| Mock Input/Output・capability/Error/RT headless 回帰 | Pass（補助） | lib 91 + mock_backend 4 + mock_input_backend 13 + doctest 6。rt-verify audio-device 2 + mock input 2 |
| 実 Device IO | NotRun | `test-audio-real-input` は opt-in manual lane。通常 CI runner の実 device 権限・有無は未検証 |

### Windows / 仮想 Audio Endpoint pair / EXT-L3（`Ruviform Virtual Audio Device`）

| Case | verdict | 証拠 |
| --- | --- | --- |
| endpoint provisioning / OS enumeration / pair discovery | Pass（chain evidence） | run 47501354810 endpoint-probe ok、pair_count=1、cleanup ok |
| PCM render→capture round-trip（production backend・独立 oracle） | Pass（chain evidence） | metadata result=pass、stream-roundtrip/os-endpoint-wiring pass。stereo preserve/captured frames は rf#1191 evidence |
| Format/channel | Pass（chain evidence） | 48 kHz Stereo F32。channel width / stereo separation は rf#1191 evidence |
| Clock domain / timestamp / frame_position | Pass（chain evidence・rf#1118 risk併記） | os-endpoint wiring pass。rf#1118 OPEN の per-run リスクを併記し恒久保証にしない |
| Latency 観測 | Pass（chain evidence） | render/capture round-tripとlatency record/lifecycle oracleを含む test pass。集計summaryは限定的 |
| stop/restart lifecycle・安全停止 | Pass（chain evidence） | `render_capture_round_trip` pass、cleanup stage ok |
| permission denial + bounded recovery | Pass（chain evidence） | raw callbacks=39、restore後 re-enumerate + clean open/start/stop |
| open-stream typed invalidation | **正式 Unsupported** | raw `typed-invalidation-not-surfaced`。original live stream に OS error fact が届かない |
| device recreation + endpoint re-enumeration + manual clean reopen | **Pass（chain evidence）** | removal gate satisfied、recreate、manual clean open/start/stop、callbacks=38。automatic/transparent recoveryではない |
| bounded stall xrun probe | Pass（chain evidence） | `in_xruns=1`、callback resume、in=211/out=302 |
| positive overflow injection `capture-overflow-drop-input` | **正式 Unsupported** | rf#1186 lineage。`blocked-by-non-notification-allocation`。raw Fail表現は歴史 |
| negative injection `capture-content-gap-input-negative` | Pass（chain evidence） | sample gap検出、typed false positive なし |
| cleanup | Pass（chain evidence） | leftovers=0、errors=0 |
| 仮想 driver が再現できない物理 USB 抜去・特定機種 driver・ADC/DAC遅延 | Deferred/NotRequired（通常必須ではない） | POLICIES.md §2.1 の物理適合性限界。未保証として記録 |

### macOS / CoreAudio / CI runner

| Case | verdict | 証拠 |
| --- | --- | --- |
| Native Build/Link | Pass（補助。`543dced7` exact-SHAはNotRun） | run 47470270457 verify-macos job 145516890545 + `crates/` zero diff chain |
| Mock/headless・型付きエラー面・clock_profile・RT | Pass（補助） | lib 63 + mock_backend 4 + mock_input_backend 13 + doctest 6 |
| 実 InputStream capture・timestamp実測・frame_position | NotRun | macOS 実機 lane なし。cpal path の `frame_position=None` は正直応答で実測ではない |
| `input_latency()`/`output_latency()` 実値 | Unsupported（contract上`Ok(None)`）+ 実測 NotRun | portable cpal path は latency query を持たない |
| same-clock duplex 実測 | NotRun | unit/headless contract のみ |
| device loss・permission denied・xrun 実機 | NotRun/Deferred | macOS 実機 session 未実施 |

### Linux / ALSA（+ opt-in PipeWire）/ CI runner

| Case | verdict | 証拠 |
| --- | --- | --- |
| Native Build/Link | Pass（補助。`543dced7` exact-SHAはNotRun） | run 47470270457 verify ubuntu job 145516890464 + `crates/` zero diff chain |
| Mock/headless・型付きエラー面・clock_profile・RT | Pass（補助） | lib 63 + mock_backend 4 + mock_input_backend 13 + doctest 6・rt-verify |
| PipeWire backend（`pipewire-backend` feature） | NotRun | opt-in feature・CI未踏 |
| PulseAudio/JACK host | Unsupported（adapter未公開） | `ruviform-audio-device` の公開 surface に経路が存在しない |
| 実 InputStream capture・latency・duplex・device loss・permission・xrun | NotRun/Deferred | Linux 実機 lane なし。ALSA runner には音声 device がない |

### 横断

| Case | verdict | 証拠/理由 |
| --- | --- | --- |
| close target `543dced7` exact-SHA Full CI（3OS Build/Link + headless回帰） | **NotRun** | exact-SHA run total_count=0。pin revision `8ed7cd7d` success + `crates/` zero diff chainを併記するが繰り上げない |
| close target `543dced7` exact-SHA virtual-audio-driver-probe | **NotRun** | exact-SHA runなし。probe SHA `413f8a3a` success + measurement surface zero diff chainを併記するが繰り上げない |
| audio-device MSRV（rust 1.89） | NotRun | `msrv-verify` の対象外 |
| `realtime` feature | NotRun | opt-in・CI laneなし・専用 mise taskなし |
| 物理 fault | Deferred/NotRun | 物理USB抜去・実OS permission denied・物理xrunは仮想 evidence に昇格しない |
| SV固有の録音/Frame相関受入 | 対象外（委譲） | synvelis#115/#117・Issue #315。ruviform #251 の OS-L1/EXT-L3 evidence の範囲外 |

## 7. 実機証拠の引用（CI/probe 証拠との区別）

以下は opt-in manual lane（`mise run test-audio-real-input`、feature `real-device`）の過去実機証拠であり、通常 CI や virtual-audio-driver-probe では実走しない。仮想 endpoint の Pass と混同しない。

| PR | merge commit | 実機環境 | 結果 |
| --- | --- | --- | --- |
| [#568](https://github.com/scarecrow173/ruviform/pull/568) | `68accdc7`（2026-11-11） | Windows 11 x64・Audient iD4・WASAPI・44.1 kHz F32 Stereo | `test-audio-real-input` 4/4 Pass。capture 192 callbacks/84,672 frames、order violations=0、input latency 実効 10.04–10.12 ms、domain一致、format拒否。device loss は既定 endpoint 切替の代替 trigger |
| [#581](https://github.com/scarecrow173/ruviform/pull/581) | `2db36a54`（2026-11-12） | 同上 | `test-audio-real-input` 5/5 Pass。`E_ACCESSDENIED`→`Backend("permission_denied")` parity。実効 output latency min=0/max≈32.0 ms/mean≈30.9 ms、errors=0、xrun=0 |

## 8. Issue #251 AC row disposition（GitHub checkbox は更新しない）

| Issue 本文の AC row | disposition | evidence / 不足理由 |
| --- | --- | --- |
| Virtual-first移行: Windowsで使用するWASAPI入力/出力を仮想Endpoint→本番Backendで PCM/Clock/Format/xrun/reconnect/permission（再現可能Caseのみ）を独立Oracle判定 | **NotRun**（close target exact-SHAとしては未確認。capability evidence は chain 上に存在） | PCM/Clock/Format/lifecycle/permission/bounded xrun/negative injection/manual reopen は run 47501354810 + measurement chain。positive overflow と open-stream typed invalidationは正式Unsupported。`543dced7` exact-SHA probeはNotRun |
| cpal InputStream→SPSC/Callback・Timestamp/Clock/Latency・same-clock/RT headless実装（PR #538） | **Pass** | Issue checkbox済み。PR #538、PR #568/#581、OS-L1 headless/RT evidence |
| Windows Audient iD4/WASAPI 実機5/5・permission_denied headless写像を過去証拠保持 | **Pass** | Issue checkbox済み。PR #568/#581。仮想EXT-L3や実OS permission denied Passへ昇格しない |
| 既存CIの3OSで Audio Device関連 Build/Link・Mock Input/Output・capability/Error/Timeout/RT headless回帰を対象SHA確認 | **NotRun**（close target exact-SHA。pin revision exact-SHA + zero diff chainあり） | run 47470270457 @ `8ed7cd7d` は Pass。`8ed7cd7d..543dced7 -- crates/` zero。ただし `543dced7` exact-SHA run total_count=0 |
| 非Windows実Backendの実装有無とUnsupported契約を正確に記録し、存在しないDevice IOを実動作したと主張しない | **Pass**（記録要件） | §5.2。macOS/Linuxの実IOはNotRun/Deferred、`None`/`Ok(None)`は実測Passではないと明記 |
| Windows GUI-L2/EXT-L3 Required: 仮想Audio Endpoint→本番WASAPIで PCM/Clock/Format/Latency/復旧・安全停止を固定信号+独立Oracle判定 | **NotRun**（close target exact-SHAとしては未確認。capability evidence は chain 上に存在） | run 47501354810で PCM/Clock/Format/Latency観測/stop-restart/cleanup/permission/manual reopen/bounded xrun/negative injection Pass。open-stream invalidationとpositive overflowは正式Unsupported。`543dced7` exact-SHA probeはNotRun |
| macOS/Linux L1必須: Native Build/Link、必要Feature・Headless/RTの既存CIを同候補SHA確認 | **NotRun**（close target exact-SHA。pin revision exact-SHA + zero diff chainあり） | run 47470270457 verify ubuntu/macos + rt-verify Pass。`realtime`/`pipewire-backend`はNotRun、実DeviceはDeferred/NotRun |
| 能力別判定: 実環境未測定・Fail・NotRunをPassにしない。OS/機能/Device/Format/URL、NotRequired/Deferred理由を分け、CI増設なし | **Pass**（この evidence refresh の記録要件） | 本 report §1–§7。CI/workflow dispatch/rerun/増設なし。旧Failとformal Unsupportedを区別 |

## 9. close-readiness assessment（recommendation。close decision は Coordinator）

### 9.1 close を支持する evidence

- production Rust crate lineage: `8ed7cd7d` exact-SHA Full CI/Daily CI successがあり、`8ed7cd7d..543dced7 -- crates/` は zero。`543dced7` の production Rust crate 内容は exact-SHA CI 済みの pin revision と同一である。
- probe measurement surface lineage: run 47501354810 は probe SHA `413f8a3a` exact-SHAで成功し、`413f8a3a..543dced7 -- crates/ drivers/ tools/ .github/workflows/virtual-audio-driver-probe.yml` は zero。`mise.ci.toml`/`mise.ci.lock`/`Cargo.toml`/`Cargo.lock` も zero、probe関連mise task blockも同一である。
- rf#1191 の formal classification により、device-loss の Unsupported境界と manual reopen/recovery Pass が分離された。rf#1186 lineage により positive overflow injection は正式 Unsupported、negative injection Pass、bounded stall probe Pass に整理された。

### 9.2 blocking rows / close前に Coordinator が判断すべき論点

1. **exact-SHA evidence policy**: `543dced7` exact-SHA Full CI/probe completed run は存在しない。pin-lineage chain を Issue #251 の「対象SHAで確認」に対する十分な integration target evidence とみなすかは Coordinator judgment である。Workerは Passへ繰り上げない。
2. **reconnect/復旧の解釈**: open-stream typed invalidation は正式 Unsupportedなので、AC が要求する reconnect を「既存streamへのOS invalidation通知と自動/透過復旧」と解釈するなら未達である。一方、「device recreation + endpoint re-enumeration + manual clean reopen という再現可能な bounded recovery」と解釈するなら run 47501354810 の Pass evidence がある。
3. **positive overflow xrunの解釈**: deterministic positive overflow injection は公開契約上の non-notification allocation 限界で正式 Unsupported。bounded stall xrun probe Passとnegative injection Passをもって「再現可能Caseのみ」を充足したと判断できるかは Coordinator judgment である。

### 9.3 non-blocking residual risks（closeする場合も残す）

- 物理USB抜去、物理的な恒久permission denied、物理xrun/underrun、特定機種driver、ADC/DAC遅延は仮想では未保証。Deferred/NotRunでありPassではない。
- macOS/Linux実機IOはNotRun/Deferred。現行必須はOS-L1までだが、将来利用要件が発生した時点でL2/L3をRequiredへ昇格する。
- `realtime` feature、PipeWire backend、audio-device MSRVはNotRun。
- rf#1118 OPENのtimestamp観測リスクは同一driver/test/observability領域に残る。runごとの实测として扱う。
- Synvelis/AudioLensなどConsumer側受入は別Ownerの責務であり、本 reportの範囲外。

### 9.4 recommendation

Workerの recommendation は **conditional close-ready** である。pin revision `8ed7cd7d` exact-SHA CI と probe SHA `413f8a3a` exact-SHA EXT-L3 を、それぞれ zero diff chain で `543dced7` の integration target evidence として採用し、かつ reconnect/復旧を open-stream automatic recovery ではなく manual clean reopen を含む bounded recovery capability として能力別に受け入れるなら、Issue #251 の残り AC は evidence 上おおむね説明可能な状態に達している。

逆に exact-SHA completed run を厳密に要求する、または reconnect を open-stream typed invalidation / automatic recovery の意味に要求するなら、Issue #251 は close-readyではない。最終的な close/keep-open/partial-close、Issue checkbox更新、後続 slice 起票は Coordinator の統合判断である。Workerは GitHub 上の状態を変更しない。

## 10. 判定まとめ

- close target `543dced7` exact-SHA OS-L1 CI/probeは **NotRun**。pin/probe chain evidenceは強いが、exact-SHA Passへ繰り上げない。
- OS-L1 headless/RT evidenceは pin revision `8ed7cd7d` exact-SHAで Pass。`crates/` zero diff chainによりclose targetのproduction Rust crate内容は同一。
- 仮想EXT-L3 evidenceは probe SHA `413f8a3a` exact-SHAで、PCM/format/clock/latency観測/stop-restart/cleanup/permission/bounded xrun/negative injection/manual reopenは Pass。measurement surface zero diff chainによりclose targetのprobe対象内容は同一。
- open-stream typed invalidationは正式 Unsupported。manual clean reopen/recovery Passと混同しない。
- positive overflow injectionはrf#1186 lineageの正式 Unsupported。旧Fail表現は当時のraw observationとしてのみ保持する。
- 物理faultとmacOS/Linux実機はDeferred/NotRunを維持する。
