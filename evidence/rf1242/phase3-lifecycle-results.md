# RF#1242 C2 Native Dock Phase 3（Lifecycle / Isolation slice）実測結果

- 実施日: 2026-12-13（lane-oracle 修正 round・host-error oracle 修正 round の両方を含む最終実測。C3.1–C3.2 scope へ縮小後の再実測を含む）
- 実行者: Orca Worker（task_793752bd1e29 / dispatch ctx_e81bcba45153、oracle 修正再実測 task_c11e0cde3f4f / dispatch ctx_25c93815b530）
- directive: C2 Native Dock 技術 PoC 次 slice / case 定義: `evidence/rf1242/poc-phase0-plan.md` §7（本 PR は **C3.1 plugin process crash + C3.2 plugin process hang のみ**。C3.3 editor thread hang / C3.4 editor open failure は coordinator 指示により次 slice へ — Issue #1242、`Refs` のみで close しない）
- 実機環境: Windows 11 x64、対話 console session（実 Win32 window + 実 child process spawn）
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c3-lifecycle`）
- 生 evidence: `evidence/rf1242/phase3-lifecycle-evidence.jsonl`（7 行）
- Lane: `plugin-dock-c3-lifecycle`（test-only bin、feature `c2-poc`。production 契約変更なし）
- 判定集計: **Pass 7 / Fail 0 / NotRun 0 / Unsupported 0**（7 行: environment / dock-surface / route / C3.1×2 / C3.2 / lane）

## 今 slice で入れたもの

- **lane（`ruviform-plugin-dock-test/src/c2_poc/lifecycle.rs` + `win32.rs` + bin）**: C3.1–C3.2 を production `PluginHost` + 実 L1 `test_editor` VST3 子 process で実測。host process・test-only dock window・lane 自身が survival oracle。新規 `win32::dispatch_probe`（`SendMessageTimeoutW(WM_NULL, SMTO_ABORTIFHUNG)`）で window 所有 thread の dispatch latency を測る。
- C3.3/C3.4 用の fixture env hook（`RVF_TEST_EDITOR_ATTACH_FAIL` / `RVF_TEST_EDITOR_HANG_ON_KEYDOWN`）と lane 側実装は commit `4f8db5b6` の git 履歴に保持し、次 slice で復元する。

## fail-fast 判定

中止条件はいずれも不発: C3.1 の「host 道連れ死」は起きず（host 生存）、C3.2 の wedge は `command_timeout` 内に defined 収束した。全 case を実施した。

## 判定サマリ

| case | sub | verdict | 実測 outcome |
| --- | --- | --- | --- |
| C3.1 | abort | **Pass** | armed `Fault` abort → child exit `-1073740791`（`0xC0000409`）、host 生存。post-crash 24 blocks 全て defined substitution（`FailedConvergence`、audio error 0・host error 0）。`InstanceFailed{Transport}` が handle 帰属で収束、container 消滅・orphan 0、session `Terminated{HostLost}`→`Closed`、sibling instance 正常、host UI max 2.5 ms |
| C3.1 | exit-42 | **Pass** | 同上、exit code `42`。収束系列は abort と同一（audio error 0・host error 0、host UI max 2.6 ms） |
| C3.2 | process-hang | **Pass** | armed `Fault` hang → wedge streak 確認（`wedge_substituted: 12` / `wedge_matched: 1` / `wedge_failed: 0` / `wedge_host_errors: 0`）、during-wedge 8 blocks は 0 matched / 8 substituted / 0 failed / host error 0（defined pass-through）。`SaveState` probe が `Err(Ipc)` @501 ms で `command_timeout` 発火 → `Failed{Timeout}` + kill（exit 1）。stale frame は WGC delta 0 + container 消滅で defined。host UI max 2.1 ms（wedge 中も 2.1 ms）、orphan 0、session 収束、sibling 正常 |

## 中核的な実測知見

1. **crash/hang の収束は defined**: abort/exit(42) は `InstanceFailed{Transport}`、hang は `command_timeout` → kill → `InstanceFailed{Timeout}` で、いずれも handle 帰属・session `Terminated{HostLost}`→`Closed`・orphan 0 に収束。host process・host UI（≤2.8 ms）・sibling instance は全 case で無傷。

2. **hang 中の audio は defined pass-through**: wedge 確立後の submit は child render を待たず defined substitution に落ち（during-wedge 0 matched / 8 substituted）、`command_timeout` watchdog が hung instance を kill して収束させる。音声 plane が無限にブロックされることはない。

## lane-oracle 修正の記録（初回 run の全 Fail は lane 側 bug だった）

初回 run では全 case Fail だったが、原因は製品ではなく lane oracle 側にあった — 修正後の再実測が上表:

- `destroy_instance` が `Processing` 状態に bare `Destroy` を送っていた（lifecycle gate で illegal → sibling/健全 instance の teardown が常に失敗）。確立済みの `CloseGui→StopProcessing→Deactivate→Destroy` 連鎖 + `Failed` 収束 poll + `kill_child` fallback に修正。
- `wait_failed_and_notification` が任意の `InstanceFailed` を拾い、kill し損ねた sibling の stale 通知を誤帰属していた → handle 一致のみ受理・他は drain 計数に修正。
- counter-delta 分類が `FailedConvergence` silence（counter 不変）を実 render と誤認 → `Failed` mirror guard を `submit_events` に追加。
- C3.1 の post-crash audio window が death 確認前に走っていた → `wait_failed_and_notification` の後に移動。

### host-error oracle 修正（task_c11e0cde3f4f round — 再実測は上表）

`submit_events` が `host.process` の `Err` を verdict に反映していなかった oracle 欠陥を修正。`host.process` が `Err`（`InvalidHandle`/`Lifecycle`/`Ipc`/`EndpointUnavailable` 等の host-side error）を返した block は counter delta・`Failed` mirror の有無に関わらず failure-class に分類し、`matched`/`substituted` は `Ok` のみに限定した — 以前は `Failed` mirror 収束の隙間等で `Err` + zero counter の block が defined pass-through（`substituted`）に誤分類され得た。`BlockOutcome` に `host_error: Option<HostError>` を追加して error 種別を evidence に残し、C3.1 post-crash / C3.2 wedge / C3.2 during-wedge の各 window で `*_host_errors`（count + kind 別内訳）と `*_failed` を metrics に記録。C3.2 の `audio_ok` は両 window の failure-class block 0 を要求するよう厳格化。`arm_fault` の arm 確認も `Err` block を landed と誤認しないよう `host_error.is_none()` を要求。`submit_block`（C1/C2 lane 共有）は counter-only 分類を維持し `host_error` の記録のみ追加 — 他 lane の oracle 意味論は不変。修正後の再実測では host error は全 window で 0 であり、verdict は前回 evidence を否定しない（Pass 維持・判定はより厳しい条件下でのもの）。

## 未検証範囲

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| C3.3 editor/UI-thread hang | 次 slice（本 PR scope 外） | 初回 4-case 実測では serve thread の同期 `ui.verb` marshal が wedge を audio plane へ伝播する疑いあり — 次 slice で provenance 計測により確定させる |
| C3.4 editor open failure | 次 slice（本 PR scope 外） | 初回実測では `Err(PluginFailed)` 局所収束を確認済み、次 slice で正式 case 化 |
| editor hang 中の dock pixel stale | WGC frame delta は記録するが pixel stale 判定は本 slice 範囲外 | C3.5 以降の surface case で扱う |
| `process()` hang と editor hang の複合 | C3.2/C3.3 は単独 fault のみ | 複合 fault の挙動は未定義のまま |
| GUI_DOCKED attach | wire gate が `Unsupported` | C3.9 で別途 |

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-dock-test --features c2-poc \
  --bin plugin-dock-c3-lifecycle
./target/release/plugin-dock-c3-lifecycle.exe evidence/rf1242/phase3-lifecycle-evidence.jsonl
# 対話 Windows session で実行（実 window spawn + child process kill を含む）
```
