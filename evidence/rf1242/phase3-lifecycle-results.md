# RF#1242 C2 Native Dock Phase 3（Lifecycle / Isolation slice）実測結果

- 実施日: 2026-12-13（C3.3/C3.4 復元 slice の最終実測。lane readiness 修正 round を含む）
- 実行者: Orca Worker（task_d4d17905e8bb / dispatch ctx_cb71218d844d）
- directive: C2 Native Dock 技術 PoC 次 slice / case 定義: `evidence/rf1242/poc-phase0-plan.md` §7（本 PR は **C3.1 plugin process crash + C3.2 plugin process hang + C3.3 editor/UI-thread hang + C3.4 editor open failure**。C3.5 以降・複合 fault は対象外。Issue #1242、`Refs` のみで close しない）
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080）、対話 console session（実 Win32 window + 実 child process spawn）
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `cargo build --release -p ruviform-plugin-export` + `cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c3-lifecycle`）
- 生 evidence: `evidence/rf1242/phase3-lifecycle-evidence.jsonl`（10 行、canonical = readiness 修正後の最終 run）+ `phase3-lifecycle-evidence-run{1..13}.jsonl`（全 13 run の生データ — C3.3 の verdict 分岐を検証するため全件保存）
- Lane: `plugin-dock-c3-lifecycle`（test-only bin、feature `c2-poc`。production 契約変更なし）
- 判定集計: canonical run で **Pass 10 / Fail 0**。C3.3 は run 間で verdict が分岐するため全 13 run の分布を後述（製品挙動は全 run で一致、oracle の二値判定のみが揺れる）

## 今 slice で入れたもの

- **fixture env hook（`ruviform-plugin-test-vst3/src/editor_view.rs`）**: commit `4f8db5b6` の test-only hook を byte-identical に復元 — `RVF_TEST_EDITOR_ATTACH_FAIL`（editor attach を `Err` で失敗させる）と `RVF_TEST_EDITOR_HANG_ON_KEYDOWN`（指定 `key_code` の `onKeyDown` が editor/UI thread 上で無限 spin する）。
- **lane（`ruviform-plugin-dock-test/src/c2_poc/lifecycle.rs` + bin doc）**: C3.3/C3.4 を `4f8db5b6` から復元し、PR #1313 の oracle 契約に適合 — `host.process` の `Err` を defined substitution と混同しない failure-class 分類を C3.4 post-fail window にも適用。C3.3 は checked-out `PluginEndpoint` を第 2 thread で `process_with_provenance` pump し、`SendGuiKey` が wedge する ~500 ms の間に `Observed` provenance（= 子 process の実 render のみが取り得る証拠）を採取する。
- **lane readiness 修正（本 slice で新規）**: C3.3 の trigger 前に pump 周期数（≥8 calls）と両 probe thread の parked ack を待つ gate を追加。後述の run1 で観測した「計測 thread が wedge+kill 完了後に初めて schedule され during-window が空になる」lane artifact を、製品 verdict ではなく lane precondition Fail として分離するため。

## fail-fast 判定

中止条件はいずれも不発: C3.3 の wedge は `command_timeout` 内に defined 収束（`Failed{Timeout}` → kill → `Terminated{HostLost}`）、C3.4 の open failure は `Err(PluginFailed)` で局所収束。全 case を実施した。

## 判定サマリ（canonical run = run13）

| case | sub | verdict | 実測 outcome |
| --- | --- | --- | --- |
| C3.1 | abort | **Pass** | armed `Fault` abort → child exit `-1073740791`（`0xC0000409`）、host 生存。post-crash 24 blocks 全て defined substitution（audio error 0・host error 0）。`InstanceFailed{Transport}` が handle 帰属で収束、host UI max 2.3 ms |
| C3.1 | exit-42 | **Pass** | 同上、exit code `42`。収束系列は abort と同一（audio error 0・host error 0、host UI max 2.6 ms） |
| C3.2 | process-hang | **Pass** | wedge streak 確認（`wedge_substituted: 12` / `wedge_matched: 1` / `wedge_failed: 0` / `wedge_host_errors: 0`）、during-wedge は defined pass-through（0 failed / host error 0）。`SaveState` probe が `Err(Ipc)` で `command_timeout` 発火 → `Failed{Timeout}` + kill（exit 1） |
| C3.3 | editor-keydown-hang | **Pass**（run 依存、後述） | `RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58` + `SendGuiKey` → editor/UI thread wedge を `editor_probe` が実測（`alive: true` / `answered: false` / 258 ms）。during-trigger 98 calls 中 `observed: 1`・`submit_dropped: 93`・`unobservable_missing: 3`・`failed_convergence: 1`（kill 境界）。`command_timeout` → `Failed{Timeout}` + kill（exit 1）で defined 収束、orphan 0、session `Terminated{HostLost}`、sibling 正常 |
| C3.4 | docked-gate-context | **Pass** | docked attach gate は `Err(Unsupported)` — wire gate が `GUI_DOCKED` を広告しない defined refusal（変更なし） |
| C3.4 | attach-fail-open | **Pass** | `RVF_TEST_EDITOR_ATTACH_FAIL=1` → `OpenGui` が `Err(PluginFailed)` で局所収束。session `Failed{cause: PluginFailed}` → `Closed`、instance は `Processing` 維持。post-fail audio 12 blocks 全て実 render（matched 12 / failed 0 / substituted 0 / host error 0）、sibling instance + sibling open 正常、orphan 0 |

C3.1/C3.2 は前 slice（PR #1312/#1313）の regression として再測し、全 Pass を維持 — host error は全 window・全 run で 0。

## 中核的な実測知見

### 1. C3.3: editor/UI-thread hang は audio plane へ伝播する — 初回観測の仮説を確認

**仮説（前 slice の未検証事項）**: serve thread の同期 `ui.verb` marshal が wedge を audio plane へ伝播させ、`BlockIn` を starving させる疑い。

**構造的確認（コード）**: `ruviform-plugin-export` の `serve()` は単一 thread の framed stdin/stdout loop で、`Message::Command`（`SendGuiKey` 等の GUI verb）と `Message::BlockIn`（audio doorbell）を**同一 loop で逐次処理**する。GUI verb は `dispatch_gui` → `Ui::verb` に入り、UI thread への marshal request を投げて `reply_rx.recv()` で**無制限に park** する（`gui.rs` — 「the command thread is parked on the request's reply oneshot for the entire lifetime of the handoff」「While a marshal is in flight the single-threaded command loop services no other command」）。editor UI thread が `onKeyDown` で spin すると reply が永遠に来ず、**serve loop 全体が park したまま `BlockIn` を読めない**。

**実測確認（provenance、全 well-formed run で一致）**: wedge 窓（`SendGuiKey` block ~503 ms → `command_timeout` 発火）の間、endpoint pump は ~93–98 calls を発行したが、実 render（`Observed`）は **0–1 件のみ**。内訳はほぼ全て `submit_dropped`（~93–94、submit queue の backpressure drop）+ `unobservable_missing`（3、lookahead 内に completion が来ない）で、kill 境界に `failed_convergence` が 0–1 件。pump 全体（~660–710 ms・123–135 calls）での `observed` は 19–27 件に留まり、そのほぼ全てが wedge 窓の外で発生している — wedge 中の実 render 率は ~1% 以下。editor UI thread は `editor_probe`（`SendMessageTimeoutW(WM_NULL)`）で `alive: true` / `answered: false` / ~251–259 ms（probe timeout 250 ms を使い切り）を全 well-formed run で記録 — wedge は editor thread に限定して着地し、host UI probe は wedge 中も max ~2.6 ms で無傷。

つまり **editor hang → serve loop park → `BlockIn` starvation → submit backpressure → 実 render ~0%** という伝播経路が、構造と実測の両面で確認された。`Observed` が 1 件残る run があるのは、wedge 突入前に in-flight だった block が窓内に完了した straggler と解釈するのが整合的（後述の oracle 分岐の原因）。

### 2. C3.3 verdict の run 間分岐 — 製品挙動は一致、oracle の二値判定のみが揺れる

`dsp_continued = during_observed > 0` は「窓内に `Observed` が 1 件でもあれば DSP 継続」という二値 oracle。実測では `during_observed` が **0 か 1 のどちらかにしかならない**（分布はほぼ決定的: `submit_dropped` ~93 + `unobservable_missing` 3 + straggler 0–1）ため、verdict が run ごとに Pass/Fail に分岐した。

| run 群 | C3.3 verdict | during_trigger（calls / observed / histogram） |
| --- | --- | --- |
| run1（pre-hardening） | Fail | **0 calls** — 計測 thread が wedge+kill 後に schedule された lane artifact（`convergence_oracles_ok: false`、editor probe も post-kill で `alive: false`）。製品挙動は他 run と同一（hang→timeout→kill→収束は正常発火） |
| run2,4,6,8,9（pre-hardening） | Pass ×5 | 97–98 calls / **observed 1** / `submit_dropped` ~93 + `unobservable_missing` 3 |
| run3,5,7,10（pre-hardening） | Fail ×4 | 93–97 calls / **observed 0** / 同上 histogram（±kill 境界の `failed_convergence`） |
| run11,12,13（post-hardening） | Pass ×3 | 97–98 calls / **observed 1** / 同上 histogram |

well-formed run 合計: **Pass 8 / Fail 4**（artifact run1 を除く）。histogram 自体は Pass/Fail でほぼ同一 — 違いは straggler `Observed` 1 件の有無のみ。**製品の starvation は全 run で再現しており、分岐しているのは `> 0` 閾値の二値判定だけ**である。

この oracle が「DSP が継続した」と「500 ms に 1 block だけすり抜けた」を区別できない点は、次 slice で閾値設計（例: observed 比率・最低継続数）を再検討する余地として記録する。本 slice では `4f8db5b6`/`70312545` で確立した oracle 契約を維持し、変更していない。

### 3. C3.4: editor open failure は `Err(PluginFailed)` で局所収束し audio は無傷

`RVF_TEST_EDITOR_ATTACH_FAIL=1` で editor attach を失敗させると、`OpenGui` は `Err(PluginFailed)` を返し、session は `Failed{cause: PluginFailed}` → `Closed` に収束。instance 自体は `Processing` を維持し、post-fail window の audio 12 blocks は全て実 render（matched 12 / failed 0 / substituted 0 / host error 0）。sibling instance の open を含め周辺は無傷、orphan 0。dock surface の `GUI_DOCKED` gate は `Err(Unsupported)` の defined refusal のまま。

### 4. lane artifact の記録と修正

run1（cold 初回 run）で C3.3 が `during_trigger.calls: 0` の Fail になった。原因は製品ではなく lane 側の thread scheduling: `settle(150)` 後に `SendGuiKey` を撃つが、pump/probe thread が Windows に schedule される前に ~500 ms の wedge+kill が完走し、計測 window が空になった（editor probe も kill 後の `alive: false` を記録し `convergence_oracles_ok: false` で Fail — 嘘の Pass ではなく正直な Fail ではあったが、理由が製品に見える紛らわしい形だった）。

修正として trigger 前 readiness gate を追加: pump が ≥8 calls を消化し、両 probe thread が trig channel に parked した ack を返すまで `SendGuiKey` を送らない（bound 2 s、未達なら lane precondition Fail として理由付きで記録）。probe thread の trigger 待ちは readiness bound を包含するよう 15 s に拡大。修正後 run11–13 では during-window が毎回 ~97–98 calls を保証し artifact は再現しなかった。pre-hardening の run1–10 も製品挙動の測定として有効なため evidence に残す。

## 未検証範囲

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| C3.3 `dsp_continued` oracle の閾値設計 | `> 0` は straggler 1 件で Pass になる — 分岐は実測済み、閾値変更は oracle 契約の再設計を要する | 「editor hang 中に audio が実質止まる」ことは確認済み。production で hang 隔離を要件化するなら serve loop の marshal 分離（GUI verb を別 thread/非同期化）が本命の構造修正 — 本 slice は測定のみ |
| wedge 中の `Observed` straggler の正体 | in-flight block の完了と推定されるが block 単位の追跡は未実装 | 実害はほぼない（~1%）が、完全な starvation 保証が要るなら straggler 経路の同定が必要 |
| editor hang 中の dock pixel stale | WGC frame delta は記録（wedge 中 0 frames）するが pixel stale 判定は範囲外 | C3.5 以降の surface case で扱う |
| `process()` hang と editor hang の複合、GUI_DOCKED attach | C3.5 以降・wire gate `Unsupported` | 未定義のまま / 別途 |

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-export
cargo build --release -p ruviform-plugin-dock-test --features c2-poc \
  --bin plugin-dock-c3-lifecycle
./target/release/plugin-dock-c3-lifecycle.exe evidence/rf1242/phase3-lifecycle-evidence.jsonl
# 対話 Windows session で実行（実 window spawn + child process kill を含む）
# C3.3 の verdict は run 間で分岐し得る — 全 run の生データは
# phase3-lifecycle-evidence-run{1..13}.jsonl を参照
```
