# RF#1242 C2 Native Dock Phase 3（Lifecycle / Isolation slice）実測結果

- 実施日: 2026-12-13（lane-oracle 修正 round を含む最終実測）
- 実行者: Orca Worker（task_e20cf03dd3fd / dispatch ctx_f9e3fa9db7fd）
- directive: C2 Native Dock 技術 PoC 次 slice / case 定義: `evidence/rf1242/poc-phase0-plan.md` §7（C3.1–C3.4、Issue #1242）
- 実機環境: Windows 11 x64、対話 console session（実 Win32 window + 実 child process spawn）
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 -p ruviform-plugin-export -p ruviform-plugin-dock-test --features ruviform-plugin-dock-test/c2-poc`）
- 生 evidence: `evidence/rf1242/phase3-lifecycle-evidence.jsonl`（10 行）
- Lane: `plugin-dock-c3-lifecycle`（test-only bin、feature `c2-poc`。production 契約変更なし — fixture env hook 2 件の test-only 追加のみ）
- 判定集計: **Pass 8 / Fail 1 / NotRun 0 / Unsupported 0**（10 行。C3.4 の `docked-gate-context` context row を含む）

## 今 slice で入れたもの

- **fixture hook（`ruviform-plugin-test-vst3/src/editor_view.rs`、test-only）**:
  - `RVF_TEST_EDITOR_ATTACH_FAIL`（非空）— `attached` が `kResultFalse` を返し editor open を失敗させる（C3.4 注入）。
  - `RVF_TEST_EDITOR_HANG_ON_KEYDOWN`（`key_code`、10 進 or `0x` hex）— 一致する `onKeyDown` が呼び出しスレッド（子の UI thread）で `spin_loop` し続ける（C3.3 注入）。未設定時は挙動不変。
- **lane（`ruviform-plugin-dock-test/src/c2_poc/lifecycle.rs` + `win32.rs` + bin）**: C3.1–C3.4 を production `PluginHost` + 実 L1 `test_editor` VST3 子 process で実測。host process・test-only dock window・lane 自身が survival oracle。新規 `win32::dispatch_probe`（`SendMessageTimeoutW(WM_NULL, SMTO_ABORTIFHUNG)`）で window 所有 thread の dispatch latency を測る。
- **C3.3 の audio oracle は checked-out `PluginEndpoint` + `process_with_provenance`**: `SendGuiKey` が lane thread を `command_timeout` 分 block するため、during-wedge 計測は第 2 thread の endpoint pump で行う。`Observed` provenance のみが「child が実際に render した block」で、counter delta 分類では `FailedConvergence` silence（counter を動かさない defined fallback）を実 render と誤認するため provenance が必須。

## fail-fast 判定

中止条件はいずれも不発: C3.1 の「host 道連れ死」は起きず（host 生存）、C3.3 の「editor hang が process 全体を hang」は fixture の注入が editor/UI thread のみに留まることを `editor_probe`（`WM_NULL` が wedge 内で応答しない）で実測確認済み — C3.3 の Fail は fixture の再現失敗ではなく **製品側の実測結果**。全 case を実施した。

## 判定サマリ

| case | sub | verdict | 実測 outcome |
| --- | --- | --- | --- |
| C3.1 | abort | **Pass** | armed `Fault` abort → child exit `-1073740791`、host 生存。post-crash 24 blocks 全て defined substitution（`FailedConvergence`、0 error）。`InstanceFailed{Transport}` が handle 帰属で収束、container 消滅・orphan 0、session `Terminated{HostLost}`→`Closed`、sibling instance 正常、host UI max 2.5 ms |
| C3.1 | exit-42 | **Pass** | 同上、exit code `42`。収束系列は abort と同一 |
| C3.2 | process-hang | **Pass** | armed `Fault` hang → wedge streak 12（substituted）で wedge 確認、during-wedge 8 blocks は 0 matched / 8 substituted（defined pass-through）。`SaveState` probe が `Err(Ipc)` @501 ms で `command_timeout` 発火 → `Failed{Timeout}` + kill（exit 1）。stale frame は WGC delta 0 + container 消滅で defined。host UI max 2.6 ms、orphan 0、session 収束、sibling 正常 |
| C3.3 | editor-keydown-hang | **Fail** | `SendGuiKey(0x58)` → 子 UI thread が `onKeyDown` で spin → `Err(Ipc)` @514 ms（`command_timeout`）。editor `WM_NULL` probe は wedge 内で応答せず（250 ms timeout、`wedged: true`）— hang は editor thread に限定されて着地。**しかし during-trigger window（100 calls）の `Observed` provenance は 0**（`submit_dropped` 96 + `unobservable_missing` 3 + kill 境界の `failed_convergence` 1）。収束 oracle は全て Pass（host UI during-wedge max 2.6 ms、`Failed{Timeout}` 帰属、orphan 0、session 収束、sibling 正常）だが、合格条件の「audio 継続」を満たさない |
| C3.4 | attach-fail-open | **Pass** | `RVF_TEST_EDITOR_ATTACH_FAIL=1` → `OpenGui` が defined `Err(PluginFailed)`、session `Failed{PluginFailed}` に収束。post-fail audio 12/12 matched（波及なし）、instance は `Processing` のまま、orphan 0、sibling instance は env 除去後に正常 open+destroy |
| C3.4 | docked-gate-context | **Pass** | `OpenGuiWithMode{Docked}` → `Err(Unsupported)`（`GUI_DOCKED` 未広告の wire gate、context row — C3.9 の property） |

## 中核的な実測知見

1. **C3.3 Fail は製品側の構造的 finding**: L1 子 process の `serve` loop は単一 thread で `Command` と `BlockIn`（audio doorbell）を逐次 dispatch する。GUI verb（`SendGuiKey`）は `ui.verb` で UI thread へ同期 marshal し reply を park 待ちするため、editor/UI thread が hang すると serve thread ごと停止し、`BlockIn` が一切 service されない → endpoint の submit queue が溢れ `submit_dropped`、completion が来ず `unobservable_missing`、**during-wedge の実 render（`Observed`）は 0**。plugin の `process()` 自体は editor thread と独立だが、transport 層の同期 marshal が wedge を audio plane へ伝播する。C2 Native Dock の「editor hang は DSP を止めない」property は現行 L1 runner 構成では成立しない — async marshal または audio plane の分離が production 設計課題。

2. **crash/hang の収束は defined**: abort/exit(42) は `InstanceFailed{Transport}`、hang/keydown-hang は `command_timeout` → kill → `InstanceFailed{Timeout}` で、いずれも handle 帰属・session `Terminated{HostLost}`→`Closed`・orphan 0 に収束。host process・host UI（≤3 ms）・sibling instance は全 case で無傷。

3. **C3.4 の open 失敗は完全に局所的**: `attached` refusal は `Err(PluginFailed)` → session `Failed{PluginFailed}` に留まり、audio・instance lifecycle・sibling に波及しない。`GUI_DOCKED` は wire gate で `Unsupported` のまま。

## lane-oracle 修正の記録（初回 run の全 Fail は lane 側 bug だった）

初回 run では全 case Fail だったが、原因は製品ではなく lane oracle 側にあった — 修正後の再実測が上表:

- `destroy_instance` が `Processing` 状態に bare `Destroy` を送っていた（lifecycle gate で illegal → sibling/健全 instance の teardown が常に失敗）。確立済みの `CloseGui→StopProcessing→Deactivate→Destroy` 連鎖 + `Failed` 収束 poll + `kill_child` fallback に修正。
- `wait_failed_and_notification` が任意の `InstanceFailed` を拾い、kill し損ねた sibling の stale 通知を誤帰属していた → handle 一致のみ受理・他は drain 計数に修正。
- counter-delta 分類が `FailedConvergence` silence（counter 不変）を実 render と誤認 → `Failed` mirror guard + C3.3 は provenance 計測へ移行。
- C3.1 の post-crash audio window が death 確認前に走っていた → `wait_failed_and_notification` の後に移動。
- C3.3 の editor probe が 900 ms timeout で kill 時 teardown 中に誤って "answered" を記録 → wedge 内に収まる 250 ms bound に短縮。

## 未検証範囲

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| editor hang 中の dock pixel stale | WGC frame delta は記録したが（`wgc_frames_during_trigger: 0`）pixel 内容の stale 判定は本 slice 範囲外 | C3.5 以降の surface case で扱う |
| GUI verb marshal の async 化 | 今回は現行同期 marshal の実測のみ | C3.3 Fail の解消には runner の marshal/audio-plane 分離が必要 |
| `process()` hang と editor hang の複合 | C3.2/C3.3 は単独 fault のみ | 複合 fault の挙動は未定義のまま |
| GUI_DOCKED attach | wire gate が `Unsupported`（context row のみ） | C3.9 で別途 |

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 -p ruviform-plugin-export \
  -p ruviform-plugin-dock-test --features ruviform-plugin-dock-test/c2-poc
./target/release/plugin-dock-c3-lifecycle.exe evidence/rf1242/phase3-lifecycle-evidence.jsonl
# 対話 Windows session で実行（実 window spawn + child process kill を含む）
```
