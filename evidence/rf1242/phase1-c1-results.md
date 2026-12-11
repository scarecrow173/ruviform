# RF#1242 C2 Native Dock Phase 1（Capture 成立性）実測結果

- 実施日: 2026-12-11
- 実行者: Orca Worker（task_3b6d5f4bc1be）
- directive: `residual-closure-2026-12-11.md` §5.7 / case 定義: `evidence/rf1242/poc-phase0-plan.md` §5
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080、共に DPI 96）、対話 console session
- Build: `--release`（`cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-poc` + `-p ruviform-plugin-test-vst3 --features l1-runner`）
- 生 evidence: `evidence/rf1242/phase1-c1-evidence.jsonl`（26 行、Requirement / Verification Verdict / Runtime Outcome を独立フィールドで記録）
- Lane: `plugin-dock-c2-poc`（test-only bin。production runner は `GUI_FLOATING` のみ広告、`GUI_DOCKED` は一切要求・広告しない）

## 判定サマリ（C1.x 単位）

| Case | Verification Verdict | Runtime Outcome | 要点 |
| --- | --- | --- | --- |
| C1.1 同一 Instance Audio Routing | **Pass** | Attached | baseline(pre-GUI)・editor-open・第2 instance negative の 3 系統すべて counter-delta oracle で matched-clean。OOS route は fire-and-forget のため submit は pacing 必須（burst は backpressure drop のみ計測する） |
| C1.2 Live Pixel Capture → Dock 合成 | **Pass** | Attached | WGC 第一候補で first frame・dock 画素一致（green fraction oracle）。DWM thumbnail も比較 arm として成立。foreign window negative control で誤混入なし |
| C1.3 描画更新の Live 反映 | **Pass** | Attached | SetGuiSize 5 trigger 全て dock pixel へ反映。dock latency p50=38.4ms / p95=65.1ms / max=65.1ms（§10.2: p95≤100ms, max≤250ms 内）。SW_HIDE で frame 停止（defined stale）、SW_SHOW で 30ms 復帰。capture restart 不要（resume_via=auto） |
| C1.4 元 Window 非露出 | **Fail** | Degraded | conceal（toolwindow + dock 背面完全 occlusion）自体は Pass・taskbar/Alt-Tab 非汚染を予測ベースで確認。ただし **完全 occlusion 状態では WGC frame が停止する**（700ms で 0 frame、window は visible/iconic=false）。hide/show cycle は Pass |
| C1.5 Window Identity / Stale Frame | **Fail** | Degraded | CloseGui→OpenGui で container/editor HWND は再生成（hwnd_changed=true）、capture は 215ms で first frame 回復、foreign WGC negative は識別可能。ただし attach generation title token が `attach-1` のまま不変（fixture の title が generation を進めない）かつ foreign overlay 配置が conceal 幾何と干渉し overlay_clean=false — oracle 側の測定限界を含む Fail |
| C1.6 Resize 画素変化 | **Fail** | Degraded | 4 step 中 3 step は dock resize→WM_SIZE→SetGuiSize→frame dims 変化が 33–42ms で end-to-end 成立。最小 step（320×240 client）は plugin view は 320×241 に追従したが capture frame dims が 626×473 のまま — container window が縮まず frame 寸法不変（plugin/runner の min-size clamp の可能性、fixture 制約として記録） |
| C1.7 Monitor/DPI | **Fail** | Degraded | (a) DPI 変更・(c) hot-plug・(d) DPI 混在は `NotRun`+`environment_blocked`（単一 DPI 環境・hot-plug 非対応、再検証条件を各行に記録）。(b) monitor 間移動は実施: dock+container とも第 2 monitor へ正しく移動（dock_on_second_monitor=true、DPI 96 一致、dock 画素 green fraction 0.93）したが **移動後 WGC frame が停止**（frames_continue=false）— occlusion starvation と同根の可能性 |

補助行: `gui-visibility/wire-verb-probe` — `SetGuiVisibility` wire verb は hide=`Ok` / show=`Err(Ipc)`。show で IPC 断・instance が terminal failed state に落ちる経路 bug/制約を実測（本 lane では case 判定に使わず end-of-lane で証拠記録）。

## 中核的な実測知見（Phase 2 以降の前提条件）

1. **WGC capture 自体は成立する**: visible な child `WS_CHILD` editor window（実体は runner 生成の top-level container 配下）から live pixel を取得し、test-only Win32 dock surface へ DIB/StretchBlt で合成できる。first frame・更新反映・resize 伝播は §10.2 閾値内。
2. **非露出と capture の同時成立が成立しない（本構成では）**: container を (i) 画面外（-32000,-32000）に置く、(ii) dock 背面へ完全 occlusion させる、の両方で **WGC の frame 配送が止まる**。occlusion は即時ではなく遅延して発現し、完全に覆われた window の surface を DWM が cull する挙動と整合する。SW_HIDE も同様に停止（defined stale）。**「window を可視のままユーザーに見せない」だけでは WGC を養えない** — 残る方式候補: 1px 残し/縁への部分露出、layered transparency、別 virtual desktop、または capture 側が surface を強制保持する API（WGC の `IsCursorCaptureEnabled`/border-required 系は不適）の検証が Phase 2 前に必要。
3. **同一 logical instance の audio routing は capture 経路と独立に成立**: editor open・conceal・resize 中も `matched-clean` block が継続し、第 2 instance との混線なし。capture 経路は audio thread を一切経由しない（WGC 専用 thread + orchestrator thread paint）。
4. **host/runner 側の制約（方式とは独立）**: `SetGuiVisibility` show が `Err(Ipc)` で instance を terminal failed にする（C1.5 の再生成不可の一因）。`test_editor` の title token は reopen で `attach-1` のまま進まず、identity oracle は HWND 変更で代替する必要あり。resize の最小 clamp は fixture/runner 側の制約。

## fail-fast 判定（§5.7）

- C1.1–C1.3 のうち **C1.1・C1.2・C1.3 は Pass** → capture 経路の存在は確認できたため fail-fast 中止条件には非該当。
- ただし **C1.4（非露出）と C1.7(b)（monitor 移動後 capture 継続）が Fail** であり、「元 window 非露出 + capture 継続の同時成立」は本 PoC の concealment 方式では**実測不成立**。directive の判定軸では Requirement=未達・Runtime Outcome=Degraded として記録し、後続 Phase の前提を「成立」とはしない。
- 推奨される次の検証: (a) 部分露出/layered/virtual-desktop 等の代替 concealment で WGC 継続可否、(b) `SetGuiVisibility` Ipc 断の原因切り分け（runner 側 wire 実装）、(c) 2 台目 display での DPI 混在・hot-plug sub-case 再実施。

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-poc
./target/release/plugin-dock-c2-poc.exe evidence/rf1242/phase1-c1-evidence.jsonl
```
