# RF#1242 C2 Native Dock Phase 3（Lifecycle / Isolation slice）実測結果 — C3.3 oracle 再設計

- 実施日: 2026-12-13（C3.3 oracle threshold / classification 再設計 slice の実測）
- 実行者: Orca Worker（task_ac1d97b172f7 / dispatch ctx_ff36bdfa5772）
- directive: PR #1314 で確かめられた C3.3 editor/UI-thread hang の starvation mechanism を前提に、`during_observed > 0` oracle が単一 in-flight straggler で Pass/Fail に揺れた問題を整理する。本 slice は C3.3 oracle を test-only で再設計し、真の audio-plane starvation と測定タイミング由来の straggler を区別する。production runner/host/core の修正、C3.5 以降、複合 fault は対象外。Issue #1242、`Refs` のみで close しない
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080）、対話 console session（実 Win32 window + 実 child process spawn）
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `cargo build --release -p ruviform-plugin-export` + `cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c3-lifecycle`）
- 生 evidence: `evidence/rf1242/phase3-lifecycle-oracle-run{1..6}.jsonl`（全 6 run の生データ）+ canonical `phase3-lifecycle-evidence.jsonl`（= oracle-run6。straggler を含む run で carryover 分類を実証するため選択）
- 旧 oracle の全 run: `phase3-lifecycle-evidence-run{1..13}.jsonl`（PR #1314 時点、flap 分析の一次データとして保存）
- Lane: `plugin-dock-c3-lifecycle`（test-only bin、feature `c2-poc`。production 契約変更なし）
- 判定集計: 6 run 全てで **C3.1/C3.2/C3.4 Pass、C3.3 は `starved` → 安定 Fail**。旧 oracle の Pass/Fail 分岐（well-formed 12 run で Pass 8 / Fail 4）は解消した

## 今 slice で入れたもの

- **C3.3 oracle 再設計（`ruviform-plugin-dock-test/src/c2_poc/lifecycle.rs`、test-only）**: during-trigger window の `Observed` provenance を *carryover*（window 先頭 `C3_CARRYOVER_CALLS = 8` calls — `c0` snapshot → `SendGuiKey` 発行 → child serve-loop park までの gap と in-flight block 分。測定タイミング由来の straggler）と *native*（wedge 突入後に child が実際に render した分）に分割し、audio plane を `continued` / `starved` / `sporadic` / `inconclusive` の 4 値で分類する。`dsp_continued` は `class == continued` に再定義。分類器 `eval_c3_audio_plane` は `Prov` slice の純粋関数で、閾値挙動を単体テスト（6 件、`c2_poc::lifecycle::tests`）で固定した
- **evidence metric 拡充**: `pre_trigger`（trigger 前の healthy baseline histogram — 同一 run 内で正規化せず記録する比較対象）、`during_trigger.observed_carryover` / `observed_native` / `observed_positions`（window 相対位置、straggler が window 先頭に集まることの直接証拠）、`audio_plane`（class + 全閾値・判定根拠の component）
- **fixture 変更なし**: `RVF_TEST_EDITOR_HANG_ON_KEYDOWN` / `RVF_TEST_EDITOR_ATTACH_FAIL` hook は PR #1314 で復元済みで変更不要

## fail-fast 判定

中止条件はいずれも不発: C3.3 の wedge は `command_timeout` 内に defined 収束（`Failed{Timeout}` → kill → `Terminated{HostLost}`）、C3.4 の open failure は `Err(PluginFailed)` で局所収束。全 case を全 run で実施した。

## 判定サマリ（canonical run = oracle-run6）

| case | sub | verdict | 実測 outcome |
| --- | --- | --- | --- |
| C3.1 | abort | **Pass** | armed `Fault` abort → child exit `-1073740791`（`0xC0000409`）、host 生存。post-crash 24 blocks 全て defined substitution（audio error 0・host error 0）。`InstanceFailed{Transport}` が handle 帰属で収束、host UI max 2.5 ms |
| C3.1 | exit-42 | **Pass** | 同上、exit code `42`。収束系列は abort と同一（audio error 0・host error 0、host UI max 2.6 ms） |
| C3.2 | process-hang | **Pass** | wedge streak 確認（`wedge_substituted: 12` / `wedge_matched: 1` / `wedge_failed: 0` / `wedge_host_errors: 0`）、during-wedge は defined pass-through（0 matched / 8 substituted / 0 failed / host error 0）。`SaveState` probe が `Err(Ipc)` で `command_timeout` 発火 → `Failed{Timeout}` + kill（exit 1） |
| C3.3 | editor-keydown-hang | **Fail（`starved`、6/6 run で安定）** | `RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58` + `SendGuiKey` → editor/UI thread wedge を `editor_probe` が実測（`alive: true` / `answered: false` / 254 ms）。during-trigger 97 calls: `observed: 1`（**position [0] = carryover**）・`observed_native: 0`・`submit_dropped: 93`・`unobservable_missing: 3`。pre-trigger 38 calls は `observed: 23`（~61%）。`command_timeout` → `Failed{Timeout}` + kill で defined 収束、orphan 0、session `Terminated{HostLost}`、sibling 正常 |
| C3.4 | docked-gate-context | **Pass** | docked attach gate は `Err(Unsupported)` — wire gate が `GUI_DOCKED` を広告しない defined refusal（変更なし） |
| C3.4 | attach-fail-open | **Pass** | `RVF_TEST_EDITOR_ATTACH_FAIL=1` → `OpenGui` が `Err(PluginFailed)` で局所収束。session `Failed{cause: PluginFailed}` → `Closed`、instance は `Processing` 維持。post-fail audio 12 blocks 全て実 render（matched 12 / failed 0 / substituted 0 / host error 0）、sibling instance + sibling open 正常、orphan 0 |

C3.1/C3.2/C3.4 は前 slice（PR #1312–#1314）の regression として 6 run 全てで再測し、全 Pass を維持 — host error は全 window・全 run で 0。

## 中核的な実測知見

### 1. C3.3 oracle 再設計 — straggler を continuation と数えない分類器

旧 oracle `dsp_continued = during_observed > 0` の欠陥は二重だった: (a) during-window の `Observed` は 0 か 1（in-flight straggler）にしかならず verdict が run 間で揺れた、(b) 仮に `Observed = 1` で Pass しても、それは「wedge 中に audio が継続した」ではなく「窓に 1 block だけすり抜けた」ことの証明でしかなかった — case property（editor hang が DSP/audio を止めない）に対して誤った合格証拠だった。

再設計は `Observed` を**位置で**分ける。window 先頭 `C3_CARRYOVER_CALLS = 8` calls（5 ms cadence で ~40 ms）は `c0` snapshot → `SendGuiKey` 発行 → child serve-loop park までの gap（IPC + `ui.verb` marshal + UI dispatch、実測では単一桁 ms）と in-flight block 深度（~1）を包含する carryover zone であり、ここに落ちた `Observed` は pre-park render の完了信号 = 測定タイミング由来の straggler。zone 以降（native zone ~89 calls）に落ちた `Observed` だけが「park したはずの serve loop が wedge 中に render し続けた」= DSP 継続の証拠になる。

分類規則:

- `continued`: `observed_native >= 8` かつ `observed_native * 4 >= native_zone_calls`（native zone の ≥1/4）— 持続的な native render
- `starved`: `observed_native == 0` かつ window 全 call が starvation signature（`Observed`/`SubmitDropped`/`UnobsMissing`/`FailedConv`）に収まる — serve-loop park が `BlockIn` を starving する PR #1314 の mechanism そのもの
- `sporadic`: native render が閾値未満で存在 — 継続とも清浄な starvation とも言えない中間態を正直に分離
- `inconclusive`: window が `C3_MIN_WINDOW_CALLS = 16` 未満、または signature 外の provenance（`Warmup`/`InvalidAct`/`UnobsRejected`/`UnobsMismatch`/`Other`/`Err`）を含む — 説明できない provenance を `starved` に折り畳まない

`dsp_continued` は `class == continued` に再定義され、verdict は `dsp_continued && convergence_ok` を維持。**oracle の緩和はしていない** — straggler を continuation 証拠から構造的に除外しただけで、`starved`/`sporadic`/`inconclusive` は全て Fail であり、Fail を隠す方向の変更は一切ない。

### 2. 6 run の安定性 — straggler は常に window 位置 0 に落ちる

| run | C3.3 verdict | class | during calls | observed | carryover | native | observed_positions | pre observed/38 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| oracle-run1 | Fail | starved | 97 | 0 | 0 | 0 | [] | 23 |
| oracle-run2 | Fail | starved | 97 | 0 | 0 | 0 | [] | 25 |
| oracle-run3 | Fail | starved | 98 | 1 | 1 | 0 | [0] | 27 |
| oracle-run4 | Fail | starved | 98 | 1 | 1 | 0 | [0] | 24 |
| oracle-run5 | Fail | starved | 99 | 0 | 0 | 0 | [] | 25 |
| oracle-run6 | Fail | starved | 97 | 1 | 1 | 0 | [0] | 23 |

straggler が出た run（3,4,6）では `Observed` は**必ず window 位置 [0]** に落ち、`observed_native` は全 run で 0 — 「wedge 突入時に in-flight だった block が窓内に完了した」という解釈と完全に一致し、carryover zone の設計が実測で裏付けられた。旧 oracle ではこの 1 件が Pass/Fail を分けていたが、新 oracle では位置により構造的に除外され、**6/6 run で同一分類 `starved` → 同一 verdict Fail** になった。

pre-trigger baseline は全 run で 38 calls 中 23–27 observed（~61–71%）— wedge 窓内の native observed 率 0% との間に ~60 倍の開きがあり、regime は明確に二峰性を持つ。

### 3. 製品挙動の再確認 — starvation mechanism は不変

6 run 全てで PR #1314 の mechanism が再現: during-trigger ~97–99 calls の内訳はほぼ `submit_dropped` ~93–96 + `unobservable_missing` 2–3 + carryover `observed` 0–1 + kill 境界 `failed_convergence` 0–1。pump 全体（~660–710 ms・135–137 calls）でも `observed` は 20–27 件に留まり、そのほぼ全てが wedge 窓の外。editor UI thread は `editor_probe` で `alive: true` / `answered: false` / ~250–259 ms（probe timeout 使い切り）を全 run で記録 — wedge は editor thread に限定して着地し、host UI probe は wedge 中も max ~2.5–2.9 ms で無傷。`hang_key_elapsed` ~503 ms = `command_timeout` 500 ms + marshal/timeout 経路の slack で defined 収束。

### 4. C3.3 verdict の意味 — 安定した正直な Fail

C3.3 の case property は「plugin の editor/UI thread のみの hang が DSP/audio を止めない」（phase0-plan §7 C3.3、合格条件「audio 継続」）。実測では editor hang → serve loop の同期 `ui.verb` marshal park → `BlockIn` starvation → audio plane ~0% render が全 run で再現しており、**property は製品側で違反されている**。新 oracle はこの違反を `starved` として決定的に報告する — これは negative control（「editor hang が audio callback を停止させる場合の検出」）が正しく発火した結果であり、lane の欠陥でも測定 artifact でもない。production 修正（serve loop の marshal 分離など）は本 slice の対象外であり、別 Issue で扱うべき製品 gap として evidence に記録する。

## 閾値・窓・provenance の根拠

| 要素 | 値 | 根拠 |
| --- | --- | --- |
| during 窓 | `prov[c0..c1)` — `SendGuiKey` block 中に完了した pump call | lane thread が wedge 中 block されるため endpoint pump を第 2 thread で並走させた既存設計を維持。`c0`/`c1` は `AtomicU64` の call 完了カウンタで窓端を決定的に取る |
| pre 窓 | `prov[..c0)` — trigger 前の同一 pump 連続区間 | 同一 run・同一 child・同一負荷での healthy baseline。機械差を吸収する正規化基準として evidence に記録（分類器自体は絶対閾値 — 後述） |
| carryover zone | window 先頭 8 calls（~40 ms） | snapshot→park gap は IPC + marshal + UI dispatch で単一桁 ms 想定。5 ms cadence で 8 calls ≈ 40 ms は ~4–8× の余裕、~97-call window の <10%。実測で straggler は全て position [0] に着地し zone 内に収まることを確認 |
| `continued` 閾値 | `observed_native >= 8` かつ `>= native_zone_calls / 4` | healthy 観測率 ~61–71%（pre 窓実測）に対し starvation は native 0%。二峰性の中間に置く絶対+率の複合閾値で、straggler floor（≤ carryover zone ~8）より上・healthy 率の ~1/3 以下。境界 run は Fail 側に倒れる保守側設計 |
| starvation signature | `{Observed, SubmitDropped, UnobsMissing, FailedConv}` | mechanism が生成し得る bucket のみ。`Warmup`（stream 起動時のみ）・`InvalidAct`・`UnobsRejected`/`Mismatch`・`Other`・`Err` は説明不能 → `inconclusive` で Fail。signature を緩めて `starved` を広げる方向の変更はしていない |
| `min_window_calls` | 16 | well-formed window は ~97–99 calls。旧 slice run1 の lane artifact（0 calls、計測 thread が wedge+kill 後に schedule）を `starved` と誤認しないための下限 |
| `dsp_continued` | `class == continued` | 旧 `during_observed > 0` の再定義。straggler を Pass 証拠から除外しつつ、真の DSP 継続（native render 持続）は引き続き Pass になり得る |

## 未検証範囲

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| C3.3 property の製品側充足 | audio plane starvation は全 run で再現・安定 Fail として確定。修正は production runner/host/core の領域で本 slice 対象外 | 「editor hang 中に audio が実質止まる」ことが決定的に確定。serve loop の marshal 分離が本命の構造修正 — 別 Issue 候補 |
| straggler の block 単位追跡 | `observed_positions: [0]` で carryover 着地は実測確認済み。submit/completion の block 対応付けは endpoint に計装がなく未実装 | 実害なし（carryover zone で構造的に除外済み） |
| `sporadic`/`inconclusive` class の実 run 例 | 現行製品では `starved` のみ観測。分類器の分岐は単体テストで固定済み | 中間 regime が出た場合に備えた正直なラベルとして維持 |
| editor hang 中の dock pixel stale | WGC frame delta は記録（wedge 中 0 frames）するが pixel stale 判定は範囲外 | C3.5 以降の surface case で扱う |
| `process()` hang と editor hang の複合、GUI_DOCKED attach | C3.5 以降・wire gate `Unsupported` | 未定義のまま / 別途 |

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-export
cargo build --release -p ruviform-plugin-dock-test --features c2-poc \
  --bin plugin-dock-c3-lifecycle
./target/release/plugin-dock-c3-lifecycle.exe evidence/rf1242/phase3-lifecycle-oracle-runN.jsonl
# 対話 Windows session で実行（実 window spawn + child process kill を含む）
# C3.3 は新 oracle で `starved` → 安定 Fail を返す設計 — 全 6 run の生データは
# phase3-lifecycle-oracle-run{1..6}.jsonl、canonical は phase3-lifecycle-evidence.jsonl
```
