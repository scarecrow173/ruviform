# RF#1242 C2 Native Dock Phase 3（Pointer slice）実測結果

- 実施日: 2026-12-12（Judge review 指摘の修正 round を含む最終実測）
- 実行者: Orca Worker（task_e5e52b8296bc / dispatch ctx_ddcf70cbbd54、修正 rounds: task_4eb7684c369c / ctx_944cd5afa1e3、task_b071ba2ec594 / ctx_272fd8e8dfa8、task_185a8484625e / ctx_52cc30c1e3f9）
- directive: `residual-closure-2026-12-11.md` §5.8 / case 定義: `evidence/rf1242/poc-phase0-plan.md` §5（C2.0–C2.7、Phase 3 は C2.2 pointer arm を追加）
- 実機環境: Windows 11 x64、DISPLAY1 + DISPLAY2（各 1920×1080、共に DPI 96）、対話 console session
- Build: `--release`（`cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner` + `-p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-input`）
- 生 evidence: `evidence/rf1242/phase3-c2-evidence.jsonl`（61 行）+ `evidence/rf1242/phase3-c2-child-input.jsonl`（plugin 側 HWND の raw `WM_*` recorder 出力 48 件）
- Lane: `plugin-dock-c2-input`（test-only bin。Phase 2 と同一 entry に `case_c2_2_pointer` を追加。production 契約変更は wire v17 の additive verb のみ）
- 判定集計: **Pass 43 / Fail 0 / NotRun 8 / Unsupported 10**（61 行）

## 今 slice で入れたもの

Phase 2 で `Unsupported` だった C2.2 mouse/pointer 系に対し、**wire protocol に additive な pointer verb を新設**した:

- `ruviform-plugin-core`: `GuiPointerButton`（Left/Right/Middle）・`GuiPointerKind`（Move/ButtonDown/ButtonUp/DoubleClick/Wheel{delta}）・`GuiPointerEvent`{kind,x,y,modifiers} の境界語彙と、`wire::Command::SendGuiPointer`（**tag 37**）の codec。**WIRE_VERSION 16→17**（v16 は merge 済みの PR #1281 / rf#317 MIDI 2.0 UMP/MPE `MidiEvent` sub-tag vocabulary — 本 branch はその直上に rebase 済みで、history は v16→v17 の累積 bump を記録する）。
- `ruviform-plugin-host`: `HostCommand::SendGuiPointer` + composite の `command_handle`/`retarget`/`to_wire` 写像 + l1 `gui_family`/`gui_required_capabilities` への追加。L0 in-process host は `HostError::Unsupported`（plugin-API に pointer hook がなく container HWND への注入経路もないため、defined refusal）。
- `ruviform-plugin-export`（L1 runner）: `SendGuiPointer` を GUI marshal family に routing し、`deliver_pointer` が container HWND に対し `RealChildWindowFromPoint`（自身の子孫のみを見る hit-test — desktop z-order を見ない）→ `PostMessageW` で plugin GUI 子孫へ `WM_MOUSEMOVE`/`WM_*BUTTON*`/`WM_MOUSEWHEEL` を合成配送。`wParam` の `MK_*` bit は per-surface `buttons_down` bitmask + `GuiModifiers` 写像（SHIFT→MK_SHIFT、CONTROL|COMMAND→MK_CONTROL、ALTERNATE は MK_* に対応 slot がなく drop — 文書化した lossy leg）。`WM_MOUSEWHEEL` の `lParam` は screen 座標規約どおり `ClientToScreen` 経路。範囲外座標は defined drop（reply は `Ok`）。座標変換は size 用の `gui_len`（下限 1px floor）ではなく専用の `gui_coord` を使う — pointer 位置の `0` と負値は有効な client 座標であり、非有限・`i32` 範囲外のみ drop（Judge review 指摘への修正: 当初 `gui_len` 流用で `(0,0)`→`(1,1)`、負値が内部へ clamp される不具合があった。`gui_len` は `SetGuiSize`/container 生成の size 経路に残し、floor 意味論は維持）。
- fixture（`ruviform-plugin-test-vst3`）は**無変更** — Phase 2 で導入した `RVF_TEST_EDITOR_INPUT_LOG` recorder が mouse message を既に記録しており、それがそのまま配送 oracle になった。

## 計測上の分離（Phase 2 の 4 arm に wire-pointer を追加）

| arm | 経路 | 観測 oracle |
| --- | --- | --- |
| wire-verbs | `SendGuiKey`/focus/popup | title-token log + `GetGUIThreadInfo` |
| **wire-pointer-verbs（新規）** | `SendGuiPointer`（wire v17） | fixture child-input JSONL（`WM_*` + wp/lp decode） |
| sendinput-real-os | `SendInput` keyboard/mouse | dock journal + child-input JSONL |
| postmessage-control | `PostMessage` 直接 | child-input JSONL |
| dock-relay | dock wndproc → `SendGuiKey` | 両 journal |

## 判定サマリ（C2.2 pointer arm、全 14 行 Pass）

| sub | verdict | 実測内容 |
| --- | --- | --- |
| wire-pointer-move | Pass | `WM_MOUSEMOVE` が concealment 下の editor 子 HWND に到達。`lParam` は child-client 座標で container-client 指定点と一致（origin offset 実測込み ±4px） |
| wire-pointer-left-click | Pass | `WM_LBUTTONDOWN` wp=`MK_LBUTTON` → `WM_LBUTTONUP` wp=0 の OS 遷移どおり |
| wire-pointer-right-click | Pass | `WM_RBUTTONDOWN/UP` + `MK_RBUTTON` 遷移 |
| wire-pointer-middle-click | Pass | `WM_MBUTTONDOWN/UP` + `MK_MBUTTON` 遷移 |
| wire-pointer-double-click | Pass | OS の double-click stream 位置どおり `DOWN UP DBLCLK UP`（`WM_LBUTTONDBLCLK` wp=`MK_LBUTTON`） |
| wire-pointer-drag | Pass | down→move→move→up の stream で drag 中の `WM_MOUSEMOVE` が `MK_LBUTTON` を保持し、終端 `lParam` が up 点と一致 |
| wire-pointer-wheel | Pass | `WM_MOUSEWHEEL` ×2、wParam high word が +120/−120（WHEEL_DELTA detent 規約）、lParam は screen 座標 |
| wire-pointer-modifier-click | Pass | `GuiModifiers::COMMAND` → `MK_CONTROL` が `WM_LBUTTONDOWN` wParam に出る |
| wire-pointer-shift-click | Pass | `GuiModifiers::SHIFT` → `MK_SHIFT` |
| wire-pointer-out-of-bounds | Pass | container client 外 (4000,4000) は defined drop — `Ok` reply・子 record 0 件 |
| wire-pointer-origin-exact | Pass | client (0,0) がちょうど child-client (0,0) に配送（lp=`0x00000000`）— 位置変換は zero を floor しない |
| wire-pointer-negative-out-of-bounds | Pass | 負値 (-100,-100) は有効な wire 座標だが hit-test 圏外で defined drop — `Ok` reply・子 record 0 件（内部 clamp されない） |
| wire-pointer-subpixel-edge | Pass | 小数位置は device pixel に round: (±0.4)→(0,0) に着地、最終内側 pixel (cw−1.5,ch−1.5)→(cw−1,ch−1) 配送、外側端 (cw−0.5,ch−0.5)→(cw,ch) は drop |
| **wire-pointer-occlusion-contrast** | **Pass** | **capstone**: dock に完全に覆われた**同一 screen pixel** (456,411) — wire arm の配送 device point (312,221) を client 原点経由で screen に写した実測点 — で、wire click は plugin 子 HWND に `WM_LBUTTONDOWN/UP` を配送（lp=child-client 312,221）し、同一点への実 `SendInput` click は dock journal に `WM_LBUTTONDOWN/UP` を記録するが plugin 子には **0 件** — message synthesis が occlusion を構造的に迂回することを 1 row で実測。実 arm の着弾は `move_cursor_exact`（normalized 絶対座標を round 変換 + `GetCursorPos` readback で norm 空間補正する検証付き positioning — truncating 変換では pixel 端で 1px ずれ得る）と dock journal `lParam` decode の**双方が (456,411) を確認**して初めて Pass。wire arm 側も decode した child-client `lParam` を測定済み editor 原点 + container client 原点経由で screen に写し、DOWN/UP 双方が (456,411) と**完全一致**することを要求する — 両 arm の oracle は asserted pixel 一致であり tolerance はない |

Phase 2 由来の行も再実行され全て再現: concealment Pass、keyboard wire/relay/posted 系 Pass、実 OS mouse 9 probe は引き続き **Unsupported**（物理 cursor は concealment 下の plugin HWND に hit-test 不能 — これは変わらない事実であり、wire verb は OS-input 経路ではなく message synthesis であることを両 arm の併記で明示）、NotRun 8 件（auto-repeat / host-shortcut-conflict / coordinate-transform-dpi の OS-input leg / pointer-capture / focus-oscillation / popup-kinds-beyond-wire / IME / a11y）も据え置き。

## 中核的な実測知見

1. **pointer delivery は concealment の影響を受けない**: `RealChildWindowFromPoint` + `PostMessageW` は container 自身の子孫 tree のみを見るため、desktop z-order・dock occlusion・physical cursor 位置のいずれにも依存しない。Phase 2 の keyboard wire verbs と同じ「wire が運べるものは concealment を貫く」性質が pointer にも成立した。

2. **message-shaped 語彙の選択は正しかった**: VST3 `IPlugView` に pointer verb は存在せず（keys + `onWheel` のみ）、delivery は HWND message 合成が唯一の経路。wire が `Move`/`ButtonDown`/`ButtonUp`/`DoubleClick`/`Wheel` という OS message と同型の primitive を運ぶ設計により、`MK_*` bit・client 座標 `lParam`・wheel delta 規約まで OS stream と区別不能な形で plugin の wndproc に届くことを recorder が確認した。

3. **double-click 判定は host/dock 側の責務として分離できる**: wire の `DoubleClick` kind は「dock/host が OS の double-click 時間判定を行い、結果だけを運ぶ」設計。adapter は判定を再実装しない。OS-level の click timing 意味論（`GetDoubleClickTime`・実 click 間隔）は本 slice では未検証のまま（NotRun 相当 — wire pointer 行は message 形状のみを主張）。

4. **modifier の lossy leg は限定的**: `ALTERNATE`（Alt）は Win32 `MK_*` に対応 slot がなく drop される。`GuiPointerEvent` の doc と lane の metrics に明記。production で Alt+click 等が必要なら `MK_*` 語彙の拡張または別経路が要る。

5. **wire version は累積 bump として着地**: PR #1281 が WIRE_VERSION 15→16（MIDI sub-tags）で merge 済み。本 slice は post-#1281 main に rebase し 16→17 の累積変更として着地 — history は v16（MIDI 語彙）→ v17（pointer verb）を順に記録する。tag 37 は v16 時点の used tag（〜36 `ReenumerateParameters`）の次の空きで、#1281 は command tag を消費していない。

## 未検証範囲と production 採用への影響

| 未検証 | 理由 | production 影響 |
| --- | --- | --- |
| 実 OS pointer → plugin（mouse click/drag/wheel/hover の物理経路） | concealment 下で plugin HWND は hit-test 不能（構造的事実、Unsupported のまま） | production C2 で実ポインタを plugin に届けるには **dock surface が OS 入力を受けて `SendGuiPointer`（または同等語彙）へ翻訳する host 実装が必須** — keyboard の dock-relay（Phase 2 実測）と同じパターンが pointer にも必要。wire v17 でその翻訳先の語彙は存在する |
| pointer capture（drag の rect 外追従・capture-loss） | wire に capture verb なし | drag 中の capture ownership は契約設計が必要。現状 `buttons_down` は per-surface で、OS の `SetCapture` 相当は未定義 |
| horizontal wheel / `WM_MOUSEHWHEEL` | `GuiPointerKind` に水平 wheel kind なし | 必要なら `Wheel` の axis 拡張か別 kind の additive 追加で対応可能 |
| OS-level double-click timing / auto-repeat | wire は決定済み event のみ運ぶ | host/dock が `GetDoubleClickTime`・repeat 判定を担う設計を契約化する必要あり |
| DPI-scaled input transform | 本環境は全 monitor DPI 96 | `x`/`y` は `GuiSize` と同じ logical-unit≈px 規約。DPI 120/144/200 環境での transform は未実測 |
| touch/pen pointer | wire 語彙は mouse-shaped のみ | pen/touch は `GuiPointerKind` の additive 拡張で対応可能だが未設計 |
| IME / a11y / shortcut-conflict / focus-oscillation / popup-kinds | Phase 2 からの据え置き NotRun | 変更なし（pointer 追加で新たに検証可能になった項目なし）

## 再現

```sh
cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner
cargo build --release -p ruviform-plugin-dock-test --features c2-poc --bin plugin-dock-c2-input
./target/release/plugin-dock-c2-input.exe evidence/rf1242/phase3-c2-evidence.jsonl
# plugin 側 raw message log は evidence/rf1242/phase3-c2-child-input.jsonl に自動出力
# (evidence path の stem から導出 — phase2 の child log を上書きしない)
# (fixture env RVF_TEST_EDITOR_INPUT_LOG は lane が runner spawn 前に設定)
```
