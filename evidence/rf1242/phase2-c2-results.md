# RF#1242 C2 Native Dock Phase 2（Interaction Fidelity slice 1）実測結果

- 実施日: 2026-12-12
- 実行者: Orca Worker（task_c465cf402d3e / dispatch ctx_ea2514ddd5df）
- directive: `residual-closure-2026-12-11.md` §5.8 / case 定義: `evidence/rf1242/poc-phase0-plan.md` §5（C2.0–C2.7）
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080、共に DPI 96）、対話 console session
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `-p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-input`）
- 生 evidence: `evidence/rf1242/phase2-c2-evidence.jsonl`（47 行）+ `evidence/rf1242/phase2-c2-child-input.jsonl`（plugin 側 HWND の raw `WM_*` recorder 出力 19 件）
- Lane: `plugin-dock-c2-input`（test-only bin。Phase 1 の `plugin-dock-c2-poc` とは別 entry、production 契約変更なし）
- 判定集計: **Pass 29 / Fail 0 / NotRun 8 / Unsupported 10**（47 行）

## 計測アーキテクチャ（何をどう観測したか）

入力配送は 4 系統の arm を分離して記録した:

1. **wire-verbs** — `SendGuiKey`/`SetGuiFocus`/`SetGuiFocusTarget`/`SetGuiPopup`（wire v15 が持つ唯一の入力系 verb）。観測は fixture の title-token log（`kd:`/`ku:`/`f:`/`fe:`/`po:`/`pc:`/`co:`/`cc:`）と `GetGUIThreadInfo` の focus 事実。
2. **sendinput-real-os** — `SendInput` による実 OS keyboard/mouse。dock window の wndproc が journal を取り（`DockShared.inputs`）、dock click で foreground 化を `GetForegroundWindow`/`GetGUIThreadInfo` で実測。plugin 側到達は fixture の `RVF_TEST_EDITOR_INPUT_LOG`（各 plugin HWND への `GWLP_WNDPROC` subclass、JSONL）で観測。
3. **postmessage-control** — `PostMessage` で plugin 子 HWND の message queue に直接配送。OS 入力 pipeline を通らない対照群で、「HWND の wndproc に届く」ことと「plugin の key-event 経路に乗る」ことを分離する。
4. **dock-relay** — test-only の dock→wire bridge（`dock_wndproc` が観測した `WM_KEY*` を `SendGuiKey` に翻訳して plugin へ配送）。production C2 host が行うべき surface→wire 翻訳の **stand-in** であり、既存 wire verb のみを使用（契約変更なし）。

concealment は Phase 1 と同じ mutation（`WS_EX_TOOLWINDOW` + dock 背面 park + rect containment）に、hit-test 検証を追加した: container 中心（dock rect と container rect の共通内部点）で `WindowFromPoint` → `GetAncestor(GA_ROOT)` が container 自身を指さないことを要求。dock HWND は lane 中 `HWND_TOPMOST` を維持。

## 判定サマリ（C2.x 単位）

| Case | Verification Verdict | Runtime Outcome | 要点 |
| --- | --- | --- | --- |
| C2.0 Concealment | **Pass** | Attached | container 中心 hit-test が `RuviformC2PocDock` を返す真の occlusion を実測（`root_is_container=false`）。container exstyle=0x180（toolwindow+windowedge、topmost なし）、owner_hwnd=0。dock topmost 維持 |
| C2.1 Wire verbs | **Pass** | Attached | focus-on / key-down-up / modifiers（Ctrl+'e'→`kd:0005:0045:0004`）/ auto-repeat 相当の連続 down / ordering（f→kd→ku→f→kd→ku→f 完全一致）/ focus-targets（editor→element→host で `f:`/`fe:` token と `GetGUIThreadInfo` の hwnd_focus が一致）/ contract-notes（ack は同期 HostReply、generation token なし、timeout は親側のみ）の全 7 行 Pass |
| C2.1 stale-input-rejection | **Pass** | Attached | `CloseGui` 後の全 input verb（SendGuiKey/SetGuiFocus/SetGuiFocusTarget/SetGuiPopup）が defined `Err(InvalidValue)` — panic/hang/配送なし。handle-liveness による rejection で surface-generation token は存在しないことを contract-notes 行で明記 |
| C2.2 Mouse/Pointer | **Unsupported ×9 + NotRun ×1 + Pass ×1** | Attached | wire v15 に mouse/pointer verb が存在せず、concealment 下の plugin HWND は hit-test 不能 → 実 OS mouse の plugin 到達経路が**構造的に存在しない**。posted-mouse-control は `PostMessage(WM_LBUTTON*)` が子 HWND wndproc に届くことのみ確認（plugin 意味論への変換なし）。coordinate-transform-dpi は配送経路非存在のため NotRun、pointer-capture も同理由 NotRun |
| C2.3 Keyboard | **Pass（実測 3 arm）+ Unsupported ×1 + NotRun ×2** | Attached | 実 OS `SendInput` key が dock wndproc に到達（WM_KEYDOWN/CHAR/KEYUP journal + foreground=dock hwnd 実測）→ test relay 経由で plugin `kd:`/`ku:` token 一致。modifier chord（Ctrl+'e'）も relay で `mods=0x0004` 正しく配送。**no-relay control では dock は key を見るが plugin は無反応** → relay が必要十分条件であることを分離実測。`os-key-direct-to-child` は concealment により plugin HWND が hit-test 不能なため Unsupported（設計どおり）。auto-repeat は SendInput では driver 生成 repeat が起きないため NotRun、host-shortcut-conflict は host 側 arbitration が未定義のため NotRun |
| C2.4 Popup/Window | **Pass ×4 + NotRun ×1** | Attached | `SetGuiPopup(Dialog)` → `po:1` token + 実 `WS_POPUP` HWND（find_all_by_class で発見、rect [0,0,200,100]）、close → `pc:1` + HWND 破棄。`ChildWindow` → `co:1` + editor 子の `EnumChildWindows` 配下に `WS_CHILD` HWND（parent_is_editor=true）、close → `cc:1` + 破棄。popup-kinds-beyond-wire（context menu/dropdown/tooltip/file dialog/OS-modal）は wire 語彙 `Dialog`/`ChildWindow` のみのため NotRun |
| C2.7 Focus | **Pass ×4 + NotRun ×1** | Attached | dock click で foreground/active/focus が dock hwnd に遷移（`GetForegroundWindow`+`GetGUIThreadInfo` 実測）。wire focus は editor 子の `hwnd_focus` に反映（child input log に `WM_SETFOCUS`/`WM_KILLFOCUS` 記録）。hostwindow-focus-return で `f:0` token、focus-return 後の key 配送も成立。focus-oscillation-multi（複数 instance の arbitration・OS-modal 奪取・monitor 移動跨ぎ）は単一 instance 計測の範囲外で NotRun |
| C2.5 IME | **NotRun** | — | wire は key event のみ運び IME composition 語彙を持たない。CJK 入力経路は production 契約の拡張が前提 |
| C2.6 Accessibility | **NotRun** | — | concealment が支援技術からも plugin を隠すかは UIA/MSAA tree の観測が必要で本 slice 未実装 |

補助行: `child-diagnostics/stderr-tail` — lane 終了時点で runner child は healthy（diagnostics record なし、`InstanceFailed` notification なし）。`posted-message-control`/`posted-mouse-control` は対照群として Pass 記録（後述の分離知見）。

## 中核的な実測知見（Phase 3 以降の前提条件）

1. **concealment 下で wire verbs は完全に機能する**: `SendGuiKey`/`SetGuiFocus`/`SetGuiFocusTarget`/`SetGuiPopup` は dock-occlusion concealment 状態の plugin に対し、title-token log・`GetGUIThreadInfo`・HWND 生成/破棄の 3 系統の oracle で期待どおり配送される。modifier bit・key_code・ordering・focus target の semantics も wire 契約どおり。**wire が運べる入力は concealment の影響を受けない**。

2. **実 OS 入力は dock surface まで到達し、relay があれば plugin に配送される**: `SendInput` の key/mouse は foreground 化した dock の wndproc に `WM_KEY*`/`WM_*BUTTON*`/`WM_MOUSEMOVE`/`WM_MOUSEWHEEL` として到達する（journal 実測）。dock→plugin の配送には host 側の翻訳（本 lane では test-only relay = `SendGuiKey` 呼出し）が必須で、**relay なしでは plugin に何も届かない**（no-relay control で分離実測）。つまり production C2 で「dock 上の実入力を plugin に届ける」には、dock surface が OS 入力を受けて wire verb（または将来の mouse/pointer 契約）へ翻訳する host 実装が必要 — wire v15 の語彙では keyboard + focus + popup のみカバー可能。

3. **「HWND の message queue に届く」と「plugin の key-event 経路に乗る」は別物**: `PostMessage(WM_KEYDOWN/UP/CHAR)` は plugin 子 HWND の wndproc に記録される（child-input.jsonl）が title-token は発火しない。`DefWindowProcW` の editor view は raw message を `IPlugView::onKeyDown` 意味論に変換しない — plugin が key event を得る経路は runner の GUI 層（wire verb → view 転送）に限定される。mouse も同様で、`PostMessage(WM_LBUTTON*)` は wndproc 到達のみ。

4. **★ owner hint が dock-occlusion concealment を構造的に不可能にする（最重要 finding）**: `OpenGui.parent` の payload は runner が container に `GWLP_HWNDPARENT`（owner）として適用する。Phase 1 と同じ `parent=dock.hwnd()` では、Win32 の「owned window は常に owner より上」の z-order 規則 + 観測された `WS_EX_TOPMOST` 波及により、container が dock より上に留まり hit-test が editor child を返し、実 click の foreground も container になった（dock_inputs 空・foreground=container hwnd を実測）。`parent payload=0`（owner なし）+ `HWND_NOTOPMOST` で concealment が成立した。**production C2 で host surface が plugin container を own する設計を取ると同じ罠を踏む** — concealment には (a) owner を持たない container 配置、または (b) owner 関係を持たない別 concealment 機構（非表示化+別 surface 合成など）が必要。

5. **Phase 1 の concealment 記述への影響（正直な訂正）**: Phase 1 も `parent=dock.hwnd()` で OpenGui しており、C1.4 の「occluded-behind-dock」は **rect containment oracle のみで hit-test 検証をしていなかった**。Phase 2 の診断が示すところでは、owner=dock + topmost 波及の構成では container は dock より上に描画されていた可能性が高い。C1.x の capture 判定自体は z-order 非依存（WGC は可視 window を捕捉する）なので **Pass 判定は維持される** が、「非露出」の実態は幾何学的包含であり、hit-test による非露出証明ではなかった。Phase 1 evidence の再 hit-test 検証は未実施（本 lane の知見として記録）。

6. **popup wire verb は concealment 下で clean に動作する**: 過去 run で観測した `SetGuiPopup` → `Err(Ipc)` は concealment 崩壊（plugin HWND が実 OS 入力を直接受信し child が wedge/死亡した二次症状）であり、concealment 確立後は Dialog/ChildWindow の open/close がすべて `Ok` + HWND 生成/破棄 oracle 一致。`InstanceFailed` notification drain（`try_recv_notification`）を診断に組み込んだことで、今後の transport 失敗は exit code + `FailureCause` + stderr tail で分離可能。

7. **focus ownership は wire verb で plugin 子 HWND に反映される**: `SetGuiFocus` 系は runner GUI thread 経由で editor 子に `WM_SETFOCUS`/`WM_KILLFOCUS` を配送し（child-input.jsonl に記録）、`GetGUIThreadInfo` の `hwnd_focus` が editor hwnd を指す。dock click → foreground 遷移 → wire focus 復帰 → key 配送の一連が concealment 下で成立。

## 未検証範囲と production 採用への影響

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| C2.2 mouse/pointer 全般（click/drag/wheel/hover/double-click/modifier-click/outside） | wire v15 に mouse verb なし + concealment で plugin HWND hit-test 不能 | **C2 native dock で mouse を成立させるには新 wire 契約（pointer event 語彙）または host-side mouse→wire 翻訳が必須**。現行語彙では plugin は mouse を一切受け取れない |
| C2.3 auto-repeat | SendInput は driver-level repeat を生成しない（物理 keyboard 依存） | 実機 keyboard での repeat 挙動は未計測。wire の `GuiKeyEvent` に repeat flag はなく、host が repeat をどう扱うか未定義 |
| C2.3 host-shortcut-conflict | host/application の shortcut arbitration が未定義 | production host が消費する shortcut と plugin へ転送する shortcut の境界を契約で定義する必要あり。現 wire に「consumed」marker なし |
| C2.2 coordinate-transform-dpi / pointer-capture | mouse 配送経路非存在のため計測不能 | pointer capture（drag の rect 外追従）は mouse 契約と同時に設計が必要 |
| C2.4 popup-kinds-beyond-wire | wire 語彙が `Dialog`/`ChildWindow` のみ | context menu/dropdown/tooltip/file dialog/OS-modal は契約拡張なしに表現不能。z-order/clip/activation policy も未定義 |
| C2.7 focus-oscillation-multi | 単一 instance のみ計測 | 複数 plugin editor 共存時の focus arbitration、OS-modal dialog の focus 奪取、monitor 移動跨ぎの挙動は未検証 |
| C2.5 IME | wire に IME 語彙なし | CJK 入力は key event を超える composition 契約が必要。host が IME message を消費/誤ルーティングするリスクは設計段階で要考慮 |
| C2.6 accessibility | UIA/MSAA tree 観測未実装 | concealment が支援技術からも plugin を隠す可能性。host が代替の a11y projection を持つかは production 設計次第 |

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-input
./target/release/plugin-dock-c2-input.exe evidence/rf1242/phase2-c2-evidence.jsonl
# plugin 側 raw message log は evidence/rf1242/phase2-c2-child-input.jsonl に自動出力
# (fixture env RVF_TEST_EDITOR_INPUT_LOG は lane が runner spawn 前に設定)
```
