# RF#1316 C3.3 editor-keydown-hang starvation — production 修正 slice 実測結果

- 実施日: 2026-12-13
- 実行者: Orca Worker（task_cf6f0b48e192 / dispatch ctx_731d21705dee）
- directive: Issue #1316。PR #1315（`Refs #1315` oracle slice）で確定した C3.3 editor/UI-thread hang → serve loop の同期 `ui.verb` marshal park → `BlockIn` starvation の根本原因を、責務を所有する production runner（`ruviform-plugin-export`）で分離する。oracle（`ruviform-plugin-dock-test`）は正しい計測として一切変更しない
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080）、対話 console session（実 Win32 window + 実 child process spawn）
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c3-lifecycle`）
- 生 evidence: `evidence/rf1242/phase3-lifecycle-fix-run{1..6}.jsonl`（全 6 run の生データ）
- Lane: `plugin-dock-c3-lifecycle`（test-only bin、feature `c2-poc`。oracle/test 側は無変更）
- 判定集計: 6 run 全てで **C3.1/C3.2/C3.4 Pass、C3.3 `class=continued` → verdict Pass**。host error は全 window・全 run で 0

## 修正内容（production、`crates/ruviform-plugin-export` のみ）

serve loop が GUI verb marshal / UI dispatch に park して `BlockIn` doorbell を starving する mechanism を、コマンドループと UI スレッドの責務境界で分離した。

- **`serve()` をイベントループ化**: 専用 reader スレッド `rvf-l1-stdin` が stdin を所有し、decode 済み frame を `mpsc::channel<LoopMsg>` に push。メインループは `LoopMsg::Frame` / `GuiReply` / `Eof` / `IoError` / `DecodeError` を多重化し、**引き続き stdout の唯一の writer**（wire ordering・reply 帰属は単一スレッド契約のまま）。reader spawn 失敗時は `normalize_all()` + `ExitCode::FAILURE`
- **GUI marshal の非同期化**: `Ui::verb` は `GuiRequest::Verb { reply_id, reply: Sender<LoopMsg> }` を UI スレッドへ渡して即 `Ok(())` を返す。`ui_thread_main` の Verb arm は `run_verb` 実行後に `LoopMsg::GuiReply { reply_id, result }` をループチャネルへ post。`Runner::dispatch` は `DispatchOutcome::DeferredGui { reply_id, closing }` を返し、serve loop が `pending_gui` map（`reply_id` → `seq`/`instance`/`closing`）で対応付けて `GuiReply` 到着時に `Reply` を書く。`gui_handle` bookkeeping（`Opened` で set、`CloseGui` 成功で clear）は `RunnerCore::gui_reply` に移し、`Reply` 書き込み前に実行されるため host 視点の順序は不変
- **`RunnerCore`/`Runner`/`VideoRunner`**: `dispatch` → `DispatchOutcome`、`gui_reply`/`adopt_loop_tx` を trait に追加（video 側は default no-op/passthrough — GUI を marshal しない）。`adopt_loop_tx` は reader spawn 前に呼び、`DeferredGui` が常に返信経路を持つ
- **`SendPluginPtr` SAFETY 契約の更新**: コマンドループが park しなくなったため、UI スレッドの `&mut *plugin` は `process_host`（audio plane）と**並行し得る**。plugin format の threading 契約（VST3: `IAudioProcessor::process` は audio thread、`IPlugView`/`IEditController` は UI thread — 両者は並行実行が前提で adapter が共有状態を同期する義務を負う。CLAP も同じ分割）で正当化。`Vst3Plugin` の field 配置を確認し、audio-plane field（`processor`/`component`/scratch/event queue/midi_stats/pending_reports）と GUI-plane field（`view`/`gui_*`/`plug_frame`/`gui_request_sink`/`controller` createView 経路）は disjoint で、共有 `Rc<RefCell>` cell は `try_borrow` guard 済み。ポインタの dangling は entry 寿命 > in-flight marshal（`DestroyInstance`/`normalize_all` が先に surface を畳む）と ≤1 GUI verb/instance（host `execute` は同期）で防ぐ
- **`close_surface`/`ui.shutdown` は従来どおり park**: teardown 経路（`DestroyInstance`/`normalize_all`）で wedged UI を待つのは wedge 契約どおり — 親の `command_timeout` → kill が収束させる。変更は marshal 経路のみ

## fail-fast 判定

中止条件はいずれも不発: C3.3 の wedge は `command_timeout` 内に defined 収束（`Failed{Timeout}` → kill → `Terminated{HostLost}`）、C3.4 の open failure は `Err(PluginFailed)` で局所収束。全 case を全 run で実施した。

## 判定サマリ（canonical = fix-run1、6 run 全て同一結論）

| case | sub | verdict | 実測 outcome |
| --- | --- | --- | --- |
| C3.1 | abort | **Pass** | armed `Fault` abort → child exit `0xC0000409`、host 生存。post-crash 全 block defined substitution（audio error 0・host error 0） |
| C3.1 | exit-42 | **Pass** | 同上、exit code `42`。収束系列は abort と同一 |
| C3.2 | process-hang | **Pass** | process hang wedge 確認、during-wedge defined pass-through（host error 0）、`SaveState` probe `Err(Ipc)` → `Failed{Timeout}` + kill |
| C3.3 | editor-keydown-hang | **Pass（`class=continued`、6/6 run で安定）** | `RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58` + `SendGuiKey` → editor/UI thread wedge を `editor_probe` が実測（`alive: true` / `answered: false` / ~259 ms）。**during-trigger の `Observed` が native zone で 37–59 件の実 render を記録**（旧 oracle run では native 0 = `starved`）。`hang_key_result: Err(Ipc)`（wedged verb 自身の `Reply` は設計どおり timeout で失われる）、`dsp_continued: true`、orphan 0、session `Terminated{HostLost}` |
| C3.4 | docked-gate-context | **Pass** | docked attach gate は `Err(Unsupported)` — wire gate が `GUI_DOCKED` を広告しない defined refusal（変更なし） |
| C3.4 | attach-fail-open | **Pass** | `RVF_TEST_EDITOR_ATTACH_FAIL=1` → `OpenGui` が `Err(PluginFailed)` で局所収束、audio/sibling への伝播なし |

## 中核的な実測知見

### 1. C3.3 — starvation mechanism の解消を `Observed` provenance で実証

旧 mechanism（PR #1314/#1315 で 6+6 run 安定再現）: `SendGuiKey` marshal → `ui.verb` が wedged `onKeyDown` を待って park → serve loop 全体が停止 → `BlockIn` doorbell が処理されず `submit_dropped` ~93/97・`observed_native: 0` → `class=starved` → Fail。

修正後の 6 run 全てで、during-trigger window（`SendGuiKey` block 中に完了した pump call、~97 calls）の `Observed` provenance が **native zone で 37–59 件**に達し、`class=continued`（`observed_native >= 8` かつ `>= native_zone_calls / 4`）→ `dsp_continued: true` → verdict Pass。`Observed` は実 `process_host` render のみを数える provenance であり、oracle は一切変更していない — 計測が正しく「直った」ことを示した。

同時に wedge 自体は健在: `editor_probe` が `wedged: true`（`answered: false`、~254–259 ms で probe timeout 使い切り）、`hang_key_result: Err(Ipc)` — wedged verb 自身の `Reply` は非同期化により「失われる」のではなく「届かないまま」親の `command_timeout` が defined 収束させる、という設計どおりの振る舞い。host UI probe は wedge 中も max ~2.5–2.9 ms で無傷、session は `Terminated{HostLost}` で収束、orphan 0。

### 2. run 別の C3.3 audio_plane 分類

| run | class | dsp_continued | observed_native | during observed | carryover |
| --- | --- | --- | --- | --- | --- |
| fix-run1 | continued | true | 57 | 63 | 6 |
| fix-run2 | continued | true | 59 | - | - |
| fix-run3 | continued | true | 37 | - | - |
| fix-run4 | continued | true | 41 | - | - |
| fix-run5 | continued | true | 48 | - | - |
| fix-run6 | continued | true | 44 | - | - |

`observed_native` の絶対値は run 間で 37–59 と揺れるが、`continued` 閾値（`>= 8` かつ `>= native_zone_calls/4` ≈ 22）を全 run で十分に上回り、分類は安定。pre-trigger baseline（~61–71% observed）と同じ regime に復帰したことを示す。

### 3. 回帰 — C3.1/C3.2/C3.4 は全 run で Pass 維持

async marshal 化は GUI verb 経路のみを変更し、crash/hang/attach-fail の収束系列・wire gate・substitution policy は無変更。6 run 全てで C3.1（abort/exit-42）・C3.2（process-hang）・C3.4（docked-gate/attach-fail-open）が Pass を維持し、host error は全 case・全 window で 0。

## 検証（正規入口）

| task | 結果 |
| --- | --- |
| `mise run fmt-check` | Pass |
| `mise run check ruviform-plugin-export` | Pass |
| `mise run lint ruviform-plugin-export` | Pass（warnings denied） |
| `mise run test ruviform-plugin-export` | Pass（unit 11 + audio e2e 29 + video e2e 20 + doctest 2） |
| `mise run check-l1-real-plugin` | Pass（CLAP/VST3 adapter `host` + fixture `l1-runner` の lib/bin/test/example） |

serve loop 分離の regression test: `e2e_gui_wedged_hook_stalls_only_its_own_reply`（`l1_runner_e2e.rs`、旧 `e2e_gui_wedged_hook_stalls_the_command_loop` を置換）— `RUVIFORM_GUI_WEDGE` で `open_gui` を UI thread に park させた状態で、`OpenGui` の `Reply` が来ない（timeout）一方、後続 `Scan` が `Scanned` を返し `BlockIn` doorbell が `BlockDone{Continue}` を返すことを assert。env-blocked（container 生成失敗 → `Err(Ipc)` が hook 前に返る）分岐も維持。

## 未検証範囲

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| `sporadic`/`inconclusive` class の実 run 例 | 修正後は `continued` のみ観測。分類器の他分岐は oracle 側の単体テストで固定済み（本 slice は oracle 無変更） | 中間 regime 出現時の正直なラベルとして oracle が維持 |
| 複数 GUI verb の同時 in-flight | host `execute` が同期のため実際には ≤1。`pending_gui` map は防御的に複数対応 | wire 契約上到達不能 |
| wedged verb 中の `DestroyInstance`/`normalize_all` | teardown 経路は従来どおり `close_surface`/`shutdown` が park → 親 `command_timeout` → kill が収束（wedge 契約どおり、変更なし） | C3.3 の measured window 後の収束のみ影響、audio plane には非影響 |
| editor hang 中の dock pixel stale / C3.5 以降複合 fault | task boundary で対象外 | 別 Issue |

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-export
cargo build --release -p ruviform-plugin-dock-test --features c2-poc \
  --bin plugin-dock-c3-lifecycle
./target/release/plugin-dock-c3-lifecycle.exe evidence/rf1242/phase3-lifecycle-fix-runN.jsonl
# 対話 Windows session で実行（実 window spawn + child process kill を含む）
# C3.3 は `class=continued` → Pass を返す — 全 6 run の生データは
# phase3-lifecycle-fix-run{1..6}.jsonl
```
