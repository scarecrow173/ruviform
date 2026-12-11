# RF#1242 C2 Native Dock Phase 1（Capture 成立性）実測結果

- 実施日: 2026-12-12（再計測: conductor-fail 2/2 Judge 指摘 3 件を受け、untriggered 計測行の追加・geometry 計測窓の修正・monitor move 後 DPI/生存計測の取り直しを実施）
- 実行者: Orca Worker（task_d86f274e6a7d / 前回 task_30b66516edfa・task_3b6d5f4bc1be）
- directive: `residual-closure-2026-12-11.md` §5.7 / case 定義: `evidence/rf1242/poc-phase0-plan.md` §5
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080、共に DPI 96）、対話 console session
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `-p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-poc`）
- 生 evidence: `evidence/rf1242/phase1-c1-evidence.jsonl`（30 行、Requirement / Verification Verdict / Runtime Outcome を独立フィールドで記録）
- Lane: `plugin-dock-c2-poc`（test-only bin。production runner は `GUI_FLOATING` のみ広告、`GUI_DOCKED` は一切要求・広告しない）

## 判定サマリ（C1.x 単位）

| Case | Verification Verdict | Runtime Outcome | 要点 |
| --- | --- | --- | --- |
| C1.1 同一 Instance Audio Routing | **Pass** | Attached | floating attach 経路で baseline(pre-GUI)・editor-open・第2 instance negative の 3 系統すべて counter-delta oracle で matched-clean（24 blocks matched=24 substituted=0 dropped=0 failed=0）。docked attach は wire に存在しないことを `gui-open/docked-attach-probe` で実測（`OpenGuiWithMode{Docked}` → defined `Unsupported` refusal）。同一 logical instance の主張は floating attach に限定されることを明記 |
| C1.2 Live Pixel Capture → Dock 合成 | **Pass** | Attached | WGC 第一候補で first frame・dock 画素一致（green fraction oracle、dock_green_frac=0.928）。DWM thumbnail も比較 arm として成立。foreign window negative control で誤混入なし。`window_at_point` プローブで dock 上の topmost 状態を実測記録 |
| C1.3 描画更新の Live 反映 | **Pass** | Attached | visible-state 参照値: repaint 駆動 fps p50=59.9 / p5=57.5。concealed 状態での §10.2 ゲート: fps p50=60.0 / p5=54.6（p50≥30/p5≥24 を充足）。SetGuiSize→dock-pixel latency p50=29.9ms / p95=33.2ms / max=33.2ms（n=5、§10.2: p95≤100ms, max≤250ms 内）。SW_HIDE で frame 停止（defined stale）、SW_SHOW で 30ms 復帰。capture restart 不要（resume_via=auto） |
| C1.4 元 Window 非露出 | **Pass** | Attached | conceal（toolwindow + dock 背面）・occluded-behind-dock・exposure-summary の 3 行で **rect containment oracle により fully_covered=true を実測**（container [136,159,776,639] ⊂ dock [120,120,960,740]）。offscreen-park（-32000,-32000）は on_screen=false を実測。hide/show cycle Pass。**controlled repaint trigger 下で occlusion 中も WGC frame が継続**（repaint=47–48 frames/800ms @60Hz）— 後述の知見 2 を参照 |
| C1.5 Window Identity / Stale Frame | **Pass** | Attached | CloseGui→OpenGui で container HWND 再生成（hwnd_changed=true）・GuiHandle 再発行（GuiHandle(1)→GuiHandle(2)）・capture retarget で first frame 回復（stale 267.5ms）。foreign overlay は **visible 配置 + fresh-frame oracle** で clean=true（concealed 配置では stale last-frame が clean に見えるため可視化して測定）。attach-seq title token は 1→1 で不変（fixture 制約、metric として正直に記録・gate 対象外） |
| C1.6 Resize 画素変化 | **Pass** | Attached | 4/4 step で dock resize→WM_SIZE→SetGuiSize→container/editor geometry→WGC frame dims が end-to-end 成立（frame dims latency 0.04–0.38ms — untriggered 自発 frame が trigger より先に dims を更新するため検出は即時）。**各 step に untriggered 500ms 観測窓を追加計測: trigger なしでも resize 単独で自発 frame が 1 枚配送され dims が更新される（dims_changed=4/4, frames=4）** — class style（CS_HREDRAW/CS_VREDRAW）invalidation 由来の単発 paint であり、連続 delivery は repaint trigger なしでは得られない（static は概ね 0、live-update-latency のみ 13 frames/500ms — reshow 直後の paint backlog と解釈）ことを分離実測 |
| C1.7 Monitor/DPI | **Pass** | Attached | (b) monitor 間移動を実測: dock+container とも第 2 monitor（[1920,0,3840,1080]）へ移動、**移動直後は dock_dpi_after=96 / container_dpi=96 / 両 monitor DPI=96 で一致を実測**、移動後も repaint trigger で frame 継続（repaint=47）・dock 画素 green 0.928 で stale frame なし。(e) stale-after-move Pass。(a) DPI 変更・(c) hot-plug・(d) DPI 混在は `NotRun`（単一 DPI 環境・hot-plug 非対応、再検証条件を各行に記録）。**monitor move 後の SetGuiSize nudge で container GUI surface が崩壊する host/runner finding を実測記録**（後述・知見 4） |

補助行: `gui-open/docked-attach-probe` — `OpenGuiWithMode{Docked}` は defined `Unsupported` refusal（wire v15 gate、`GUI_DOCKED` 非広告と整合）。`gui-visibility/wire-verb-probe` — `SetGuiVisibility` hide/show とも `Err(Failed)`（host/runner 側の制約として証拠記録、case 判定には不使用）。

## 中核的な実測知見（Phase 2 以降の前提条件）

1. **WGC capture 自体は成立する**: visible な child `WS_CHILD` editor window（実体は runner 生成の top-level container 配下）から live pixel を取得し、test-only Win32 dock surface へ DIB/StretchBlt で合成できる。first frame・更新反映・resize 伝播は §10.2 閾値内。
2. **「非露出 + live capture」の同時成立は occlusion concealment で実測成立**: container を dock 背面へ **rect containment で fully covered を検証した状態**で、静止時は自発 frame がほぼ出ない（static は概ね 0 frames/500ms — live-update-latency のみ reshow 直後の backlog で 13 — paint 更新が無いためで配送停止ではない）が、**controlled repaint trigger（RedrawWindow 60Hz）に対しては frame が継続配送される**（fps p50≈60）。geometry trigger（SetGuiSize +2px→restore、750ms 窓を trigger 発行時点から計測）の応答は 0–2 frames/750ms と小さい — occlusion 下では resize 由来の単発 frame が WGC dirty-region 配送で欠落し得ることを実測（repaint trigger との対比で「描画更新なし」と「配送停止」を分離する設計は維持）。一方で **(-32000,-32000) の完全画面外配置では repaint trigger 後も 0 frame** — DWM が surface を compose しないため配送が停止する（geometry trigger の resize event frame が稀に観測されるが連続配送は成立しない）。SW_HIDE も同様に停止（defined stale）。したがって concealment の有効域は「composed されるが user に見えない」状態（dock 完全 occlusion + toolwindow）にあり、画面外退避は capture を養えない。
3. **同一 logical instance の audio routing は capture 経路と独立に成立**: editor open・conceal・resize 中も `matched-clean` block が継続し、第 2 instance との混線なし。capture 経路は audio thread を一切経由しない（WGC 専用 thread + orchestrator thread paint）。C1.1 の同一 instance 主張は floating attach に限定される（docked attach は wire に非存在）。
4. **host/runner 側の制約（方式とは独立）**: (a) `SetGuiVisibility` hide/show がともに `Err(Failed)` を返す（end-of-lane 証拠行）。(b) **monitor move 後の `SetGuiSize` wire command が `Err(Ipc)`→`Err(Failed)` を返し、container `RuviformL1GuiContainer` HWND が破棄される**（`IsWindow=false`、`MonitorFromWindow`→error 1400 を metrics 時点で実測。移動直後の repaint delivery は継続していたため、崩壊は post-move resize 経路に限定される。前回 evidence の `container_dpi=0` はこの dead HWND への `GetDpiForWindow` 失敗が原因であり、DPI 不整合ではなかった — 本計測で `container_hwnd_alive`/`container_monitor_dpi`/`grow_result`/`restore_result` を追加して原因を分離記録した）。(c) `test_editor` の attach-seq title token は reopen で `attach-1` のまま進まず、identity oracle は HWND 変更 + GuiHandle 再発行 + capture retarget で代替する。(d) `test_editor` は `DefWindowProcW` + class brush（CS_HREDRAW/CS_VREDRAW）のため、**resize 単独で class-style invalidation 由来の自発 frame が 1 枚配送され frame dims が更新される**（C1.6 untriggered 計測で実測）。連続 delivery はコンテンツ更新が無い限り自発発生せず、repaint trigger が必要 — 「resize 未伝播」と「自発 repaint なし」を分離する計測設計どおりの結果。

## fail-fast 判定（§5.7）

- C1.1–C1.3 は **Pass** → capture 経路の存在は確認済み、fail-fast 中止条件に非該当。
- C1.4（非露出 + capture 継続）・C1.6（resize 伝播）・C1.7(b)（monitor 移動後継続）は controlled-trigger 計測により **Pass** — 「元 window 非露出 + capture 継続の同時成立」は dock-occlusion concealment で**実測成立**。画面外退避（offscreen-park）は配送停止のため concealment 候補から除外。
- 未検証の残件: (a) 単一 DPI 環境のため DPI 変更 sub-case、(c) monitor hot-plug、(d) DPI 混在 multi-monitor は `NotRun` — 別環境での再検証が必要。`SetGuiVisibility` の `Err(Failed)` と monitor move 後 `SetGuiSize` の `Err(Ipc)`/`Err(Failed)` + container 崩壊は host/runner 側 bug/制約として別途切り分け対象（本 lane の capture 経路判定とは独立）。

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-poc
./target/release/plugin-dock-c2-poc.exe evidence/rf1242/phase1-c1-evidence.jsonl
```
