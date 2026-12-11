---
id: "PLAN-Rf1242PocPhase0"
type: "plan"
status: "proposed"
title: "rf#1242 C2 Native Dock 技術 PoC — Phase 0 計画と検証基準"
created: "2026-12-11"
updated: "2026-12-11"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1242"
  implements:
    - "docs/designs/rf1242-native-dock-poc.md"
  refines:
    - "docs/adr/issue-1242-native-dock-architecture.md"
metadata:
  issue: 1242
  directive: "residual-closure-2026-12-11 §5.6"
---

# rf#1242 C2 Native Dock 技術 PoC — Phase 0 計画と検証基準

## 1. 目的と範囲

本書は directive `residual-closure-2026-12-11` §5.6（Phase 0）の
成果物であり、C2（Window Capture + Host Composition）技術 PoC の
実施前に、Case 定義・実行条件・計測指標・暫定許容基準・判定軸を
確定する。**本 Phase は文書のみであり、PoC 実装コードは含まない**
（Phase 1 以降）。

確定するもの:

- 既存 P1〜P9・N1〜N9 の棚卸しと、directive §5.7〜§5.11 が要求する
  Case の補完（§5〜§9）
- 各 Case の対象 Property・独立 Oracle・実行条件・Fixture・
  Positive/Negative Control・計測指標・合格条件・中止条件・
  未保証範囲（§5.6 の 10 項目）
- 性能の暫定許容基準とその根拠（§10）
- Requirement / Verification Verdict / Runtime Outcome の独立軸
  （§2、directive §5.13）
- 責務分離と Issue 整理（§3、directive §5.14）

確定しないもの（未決裁のまま維持）:

- C2 方式の Production 採用
- `GUI_DOCKED` の Production 広告
- 既存 Wire 契約の意味変更・Production 用 Surface protocol
- Cross-process `SetParent`/`WS_CHILD` 禁止の解除
- Plugin isolation 要件・Native Dock 製品受入条件の緩和

PoC の Pass を目的として製品要求を弱めない。C2 が不成立なら
不成立をそのまま報告する（directive §5.2）。

## 2. 判定軸（directive §5.13）

各 Case の記録は 3 軸を**独立に**扱う。`Degraded` は Runtime
Outcome であり Verification Verdict ではない。

| 軸 | 値 | 意味 |
| --- | --- | --- |
| Requirement | Required / Deferred / NotApplicable | その Case が対象とする性質の要求上の扱い。Required→Deferred は人間承認が必要で、PoC 結果を見た事後的緩和は禁止 |
| Verification Verdict | Pass / Fail / NotRun / Unsupported | 検証実施の結果。fallback 契約の正しさはここで判定される |
| Runtime Outcome | Attached / Degraded / Failed / Closed / Recovering / Unavailable | 実行時に観測される状態 |

例（directive §5.13 と同型）: Docked 要求 → child が
`GUI_DOCKED` 未広告 → `OpenGui{Docked}` が `Unsupported`
（Fallback 契約の Verification Verdict = Pass）→
`open_or_degrade` が `Degraded{Floating}` を返す（Runtime
Outcome = Degraded）。この場合 **Native Dock 製品受入は未達**
であり、Degraded を Native Dock Pass に昇格させない。

補足: 既存 evidence schema `rf1242.docked-attach-boundary.v2`
（`docked-capability-boundary.json`）の `verdict_vocabulary` は
lane 単位の語彙として `Degraded` を含むが、これは完了済み
capability 契約の記録であり本 PoC の case 記録には適用しない。
本 PoC の JSONL 記録は Requirement・Verification Verdict・
Runtime Outcome を別フィールドで出力する。

## 3. 責務分離と Issue 整理（directive §5.14）

| 領域 | Owner / 状態 | 本 PoC との関係 |
| --- | --- | --- |
| Generic Production Runner | 完了（既存成果・evidence あり） | 再利用のみ。完了判定の対象にしない |
| Wire v15 Capability Contract | PR #1249/#1257 で完了 | 変更しない。`GUI_DOCKED` 未広告を維持 |
| Native Dock ADR | `proposed`（PoC 着手承認済み・Production 未決裁） | 本書は ADR の C2 仮説を検証する計画 |
| C2 Technical PoC | **Issue #1242 内で管理**（下記判断） | 本書が Phase 0、Phase 1〜6 が後続作業 |
| Native Dock Production Implementation | 採用決裁後の別 Issue | 本 PoC の結果を入力とする |
| Synvelis Product Acceptance | synvelis#176 | 本 PoC の結果を最終決裁材料とする |

**Issue 分離の判断**: C2 Technical PoC は有限な独立 Issue として
分離**せず**、Issue #1242 で管理する。理由: (a) #1242 は
Native Dock 要求の正式 Owner であり、C2 PoC はその要求の成立性
検証そのものである、(b) directive §5.14 の責務表は #1242 配下の
整理を前提としており、分離は「必要に応じて」の選択肢、
(c) Generic Runner・Wire 契約は完了済みで残件は Native Dock
要求のみであり、#1242 を閉じると後継 Owner が宙に浮く。

**#1242 Close 時の後継 Owner 方針**: #1242 を close する場合は、
残存する Native Dock 要求（C2 PoC verdict → Production 採否決裁
→ 実装 → synvelis#176 製品受入の未達分）を引き継ぐ有限な後継
Issue を**先に作成**し、#1242 本文からリンクする。close によって
未受入要求を ownerless にしない。

## 4. 対象環境と Fixture

### 4.1 対象環境（暫定 — Phase 1 初回実行時に `environment` へ記録）

| 項目 | 暫定基準 | 備考 |
| --- | --- | --- |
| OS | Windows 11 x64 | Phase 1〜4 は Windows のみ。headless/非対話 session は `NotRun`+`environment_blocked` |
| CPU | 8 core x64 以上（実機を記録） | 具体型番は evidence `environment` に記録 |
| GPU | WGC 対応 discrete GPU（NVIDIA/AMD/Intel Arc） | 実機を記録。iGPU のみの場合は別記録として区別 |
| Display | 1920×1080 @ 60Hz 単一 monitor、DPI 100% | DPI case は別途 150%/200% で実施。C1.7 の monitor 間移動・DPI 混在 sub-case には下記の追加環境が必要 |
| Multi-monitor / DPI 混在（C1.7 用） | 2 台目 display（物理または virtual display driver・HDMI dummy plug）と OS の display scale 変更手段 | Phase 1 初回時に環境有無を確認し `environment` へ記録。用意できない sub-case は `NotRun`+再検証条件（2 台目 display が用意できた時点で再実施）として記録し、未保証範囲へは逃がさない |
| Audio | WASAPI shared mode 48kHz・buffer 256〜512 samples（実設定を記録） | L1 経路は shm ring — device 依存は child 側 cadence に限定 |
| Build | `--release` profile | debug build での計測値は Pass 根拠にしない |

同一 Hardware・Audio 設定・Fixture・Plugin Instance 条件で
Baseline/Floating/C2 を比較する（§10）。

### 4.2 Fixture

| Fixture | 用途 | 備考 |
| --- | --- | --- |
| `ruviform-plugin-test-vst3` `test_editor` | Phase 1〜4 の主 fixture | 正規 VST3 ABI の実 `IPlugView`。child process 内に `WS_CHILD` editor HWND を生成し、attach generation・input token（`f:`/`kd:`/`ku:`）を window title に記録 — pixel/input/focus の独立 oracle として利用 |
| `test_fault` / `test_editor` armed-fault param | Phase 3 fault 注入 | abort/exit/hang/error/rt_alloc/bad_time/invalid mode |
| `ruviform-plugin-test-clap` `test_editor` | Phase 5 CLAP fixture | 正規 CLAP ABI・`clap.ext.gui` 対応。VST3 とは独立に検証 |
| 既存 `l1-runner`（generic artifact runner） | child process runner | SHA-256/adapter/descriptor/wire-version fail-closed 済み。本 PoC 用に `GUI_DOCKED` を広告する検証用 shim は production runner と分離して記録 |
| production `PluginHost` + `PluginEditorSessions` | host 側 | composite・slot/generation 管理は production 経路 |
| `crates/ruviform-plugin-dock-test` real-window scenario または専用 PoC bin | lane | JSONL evidence を `evidence/rf1242/` へ出力 |

OS 固有実装（WGC・input relay・window 非露出）は adapter 境界に
閉じ、test fixture 専用の入力回避処理で任意 plugin 互換性を
主張しない（§5.8）。

### 4.3 共通実行条件

全 Case に共通する条件（各 Case の「実行条件」はこれに対する
差分を記す）:

- 実 OS window・実 plugin process・production host 経路で実行
- audio 経路は同一 `PluginHandle` の Activate→StartProcessing→
  shm block 処理（`real-session-*` lane と同 oracle）
- 証跡は `evidence/rf1242/` 配下に JSONL で記録し、revision
  （verified_commit_sha）・environment・artifact hash を
  `docked-capability-boundary.json` と同型で固定する
- headless 環境では実施せず `NotRun`+`environment_blocked`
- 各 Case の Runtime Outcome（Attached/Degraded/Failed/Closed/
  Recovering/Unavailable）を独立フィールドで記録する

## 5. Phase 1 — Capture 成立性（Windows + VST3）

対象 Property: §5.7 必須 Case 全項目。fail-fast: C1.1〜C1.3 が
不成立なら後続 Phase へ進まない。

### C1.1 — 同一 Logical Instance の Audio Routing（旧 P1）

- **Property**: editor surface 表示中も同一 logical instance の
  audio routing が成立する
- **独立 Oracle**: host 側 `PluginHandle` で Activate→
  StartProcessing→shm block 処理を継続し、matched-clean counter・
  passthrough 証拠が `real-session-*` lane と同じ形で得られる
- **実行条件**: 共通条件 + `test_editor` を docked attach で open
- **Fixture**: `test_editor`（VST3）+ production PluginHost +
  l1-runner
- **Positive Control**: editor 非表示（floating baseline）で同じ
  audio oracle が Pass することを先に確認
- **Negative Control**: 別 instance の audio block を混ぜた場合に
  oracle が不一致を検出すること（誤 instance 計上の排除）
- **計測指標**: matched/total block 数、passthrough 率、block
  round-trip latency 分布
- **合格条件**: docked 表示中に matched-clean が継続し、
  instance 誤同定がない
- **中止条件**: audio oracle が docked attach と無関係に Fail
  する環境破壊（fixture/環境起因）を検出した場合は環境を切り分け
  て再実施。C1.1 単独 Fail で Phase 1 中止
- **未保証範囲**: 実デバイス audio・複数 instance 同時音声・
  plugin 固有 DSP の正当性（fixture は routing のみ検証）
- **Requirement**: Required

### C1.2 — Live Pixel Capture → Dock Surface 合成（旧 P2）

- **Property**: child window の live pixel を capture し host の
  dock surface へ合成できる
- **独立 Oracle**: `ospix` 系の独立 pixel oracle — dock 領域の
  screen-rect capture と child window 自身の raster
  （`PrintWindow`/`GetDC` diagnostic）の照合。色 fraction
  （`editor_color_fraction`）一致を証拠とし、toplevel fallback
  の重ね描きを証拠にしない
- **実行条件**: 共通条件 + WGC 第一候補。DWM thumbnail を比較
  対象として併走記録
- **Fixture**: `test_editor` の実 `IPlugView` HWND
- **Positive Control**: floating attach で同じ child window の
  pixel が `ospix` oracle で観測できること
- **Negative Control**: 無関係 window（host UI 単体）の capture
  が dock pixel と一致しないこと — stale/別 window 混入の排除
- **計測指標**: 一致 pixel fraction、capture 成功率、初回 frame
  までの時間
- **合格条件**: dock 領域に child editor の live pixel が
  oracle 照合で一致して表示される
- **中止条件**: WGC・DWM thumbnail 双方で capture が成立しない
  場合は Phase 1 中止（capture 経路不存在 = C2 の根幹不成立）
- **未保証範囲**: hardware-accelerated/layered/custom-render
  plugin window、macOS/Linux capture（monitor 構成変更・DPI
  混在環境は C1.7 で別途検証）
- **Requirement**: Required

### C1.3 — 描画更新の Live 反映と Frame Latency（旧 P3）

- **Property**: editor の描画更新が dock surface へ latency 付きで
  反映される
- **独立 Oracle**: child editor の既知の再描画 trigger
  （`test_editor` の color/geometry 変化または attach generation
  token 変化）を dock pixel の時系列差分で検出し、trigger 時刻
  → dock pixel 変化時刻の latency を記録
- **実行条件**: 共通条件 + 定期再描画を促す parameter/resize
  駆動
- **Fixture**: `test_editor`
- **Positive Control**: host 側で同一 trigger を直接描画した
  場合の latency を baseline として記録
- **Negative Control**: capture 停止状態（window occlude）で
  pixel が更新されないことを確認し、更新検出が実 capture 由来
  であることを担保
- **計測指標**: frame latency p50/p95/p99/max、更新検出率、
  capture fps（§10 閾値と照合）
- **合格条件**: 更新が定常的に反映され、frame latency が §10 の
  暫定許容基準内
- **中止条件**: latency が閾値を恒常的に超過、または更新が
  捕捉できない場合は該当 property を Fail として記録し Phase 2
  へは進まない判断材料とする
- **未保証範囲**: plugin 固有の高頻度描画・動画的更新・
  vsync 同期の品質
- **Requirement**: Required

### C1.4 — 元 Window の非露出（§5.7 補完 Case）

- **Property**: capture 対象の元 window を通常のユーザー操作に
  露出させず運用できる
- **独立 Oracle**: `ospix` screen-rect oracle + OS window
  enumeration（`EnumWindows`/`IsWindowVisible`）で、dock 表示中に
  元 window が可視重複・taskbar/alt-tab 汚染を起こさないことを
  観測。occlusion/minimize 状態での capture 継続/停止と stale
  frame を記録
- **実行条件**: 共通条件 + 元 window の offscreen/host 背後配置・
  minimize・occlude をそれぞれ実施
- **Fixture**: `test_editor`
- **Positive Control**: floating attach では元 window が可視で
  あること（対照として非露出との差を確認）
- **Negative Control**: 元 window を可視のまま残した場合に
  taskbar/alt-tab へ現れることを確認（非露出実装の有無判定）
- **計測指標**: 元 window の可視状態・重複表示の有無、
  occlusion/minimize 中の capture frame 到達・stale frame 発生、
  taskbar/alt-tab 列挙への出現
- **合格条件**: 重複表示・操作汚染がなく、occlusion/minimize
  時の capture 挙動が定義済み（継続 or defined stale 検出）で
  あること。非露出と継続 capture を同時に成立できない場合は
  その制約を明示して記録
- **中止条件**: 元 window の不可視化が plugin の描画契約と矛盾
  し capture が成立しない場合、方式制約として報告
- **未保証範囲**: 特殊 shell 環境・plugin が自身で window を
  再表示する挙動（monitor 構成変更・DPI 混在は C1.7 で検証）
- **Requirement**: Required

### C1.5 — Window Identity 追跡と Stale Frame 排除（§5.7 補完 Case）

- **Property**: capture 対象の window identity を正確に追跡し、
  stale frame・別 window の画素を誤表示しない
- **独立 Oracle**: capture 対象 HWND と dock surface に描画された
  pixel の対応を、window title token（attach generation）と
  pixel oracle の両方で照合。別 window を前面に出した場合に
  dock pixel が混入しないことを確認
- **実行条件**: 共通条件 + 対象 window の再生成・別 window の
  重ね合わせ・desktop 切替を実施
- **Fixture**: `test_editor` + 無関係 window（host UI・別 editor）
- **Positive Control**: 正しい window の pixel が dock に出る
  通常系
- **Negative Control**: 意図的に別 window を capture 対象に
  向けた場合に oracle が不一致を検出すること
- **計測指標**: 誤 window pixel の混入回数、stale frame の
  表示継続時間、identity 追跡の成功率
- **合格条件**: 誤表示が 0 件、または検出して defined failure
  に遷移する
- **中止条件**: identity 追跡が window 再生成（HWND 再利用）に
  耐えない場合は C3.6 と連携して評価
- **未保証範囲**: OS の window station 切替・RDP/リモート
  session（monitor 跨ぎ・monitor 間移動は C1.7 で検証）
- **Requirement**: Required

### C1.6 — Resize による画素変化の反映（旧 P6 の Phase 1 側面）

- **Property**: dock 領域 resize が child window の
  `SetGuiSize` に伝わり、plugin view geometry と pixel が追従する
- **独立 Oracle**: `SetGuiSize` の geometry receipt と dock
  pixel の寸法・内容差分。clip 外描画が host 側へ漏れないことを
  pixel oracle で確認
- **実行条件**: 共通条件 + dock 領域の連続 resize・極小/極大
  サイズへの変更
- **Fixture**: `test_editor`
- **Positive Control**: floating attach での同一 resize が
  plugin geometry receipt を返すこと
- **Negative Control**: resize 未通知のまま dock pixel だけが
  変わる場合を検出（plugin 非追従の識別）
- **計測指標**: resize→geometry receipt→pixel 反映の各 latency、
  clip 外 pixel の有無、resize 中の frame drop
- **合格条件**: resize が end-to-end で反映され、clip が
  host 側で成立する
- **中止条件**: plugin が resize に追従しない場合は fixture
  制約として記録し、方式不成立とは区別する
- **未保証範囲**: アスペクト比固定 plugin・最小サイズ制約
  （monitor 間移動は C1.7 で検証）
- **Requirement**: Required

### C1.7 — Monitor 構成変更・DPI 混在時の座標変換と Stale Frame（§5.7 補完 Case）

- **Property**: monitor 構成変更（monitor 追加/削除・DPI 変更・
  capture 対象 HWND の monitor 間移動・DPI 混在環境での window
  移動）時に、capture pixel の座標変換・dock surface への合成
  位置・window identity 追跡が正しく、stale frame・別 monitor
  の画素を誤表示しない（directive §5.7「DPI や Monitor 構成
  変更によって不正な座標変換が発生しない」）
- **独立 Oracle**: `ospix` pixel oracle — dock 領域 pixel と
  child window raster を変更後の座標系・scale で照合し、期待
  位置との offset/scale 誤差を px で記録。OS window 情報
  （`MonitorFromWindow`/`GetDpiForWindow`/`EnumDisplayMonitors`）
  で対象 HWND の所属 monitor・DPI・window rect を変更前後で
  記録し pixel oracle の座標系と照合。WGC frame 到着時系列で
  旧構成由来の stale frame を識別し、window title token
  （attach generation）で identity を照合する
- **実行条件**: 共通条件 + 以下の sub-case を個別 verdict で
  実施する
  - (a) 単一 monitor の DPI 変更（100%→150%/200%→100%）を
    docked 表示中に実施 — OS の display scale 設定変更で行い、
    適用方法・再起動要否を `environment` へ記録
  - (b) capture 対象 HWND の monitor 間移動（2 台目 display
    がある環境で host/dock 領域または child window を移動）
  - (c) monitor 追加/削除（hot-plug、2 台目 display がある
    環境）
  - (d) DPI 混在 multi-monitor での window 移動・DPI 境界
    跨ぎ・window が複数 monitor を跨ぐ resize — (b)(c) と
    同じ環境条件で実施
  - (e) 各構成変更イベント直後の frame が旧座標系・旧 monitor
    由来の内容で誤合成されないことの確認（(a)〜(d) に付随）
- **Fixture**: `test_editor`（window title token・geometry/
  pixel oracle 対応）。host window・dock 領域・child window を
  別 monitor へ移動可能な構成
- **Positive Control**: monitor 構成変更を行わない通常 dock
  表示で pixel oracle が一致すること（C1.2 と同じ baseline）
- **Negative Control**: (i) 変更前の DPI/monitor 座標系のまま
  合成した場合に oracle が不一致を検出すること（誤座標
  frame の識別可能性）、(ii) monitor 構成変更直後に旧構成
  由来の frame が dock に残らないこと（stale frame）、
  (iii) 別 monitor 上の無関係 window の pixel が混入しない
  こと
- **計測指標**: 座標変換誤差（期待位置 vs 観測位置の offset/
  scale、px）、構成変更検出→正しい合成への収束時間、stale
  frame の表示継続時間・発生回数、変更イベント
  （`WM_DPICHANGED`/`WM_DISPLAYCHANGE`/`WM_SETTINGCHANGE`）の
  観測記録
- **合格条件**: 実施した全 sub-case で座標変換が正しく、
  stale frame・別 window/別 monitor 画素の誤表示が 0 件
  （または defined failure として検出・記録）。各 sub-case
  が個別の Requirement/Verification Verdict/Runtime Outcome
  を持つ
- **中止条件**: monitor 構成変更で capture 経路が回復不能に
  破壊される場合は方式制約として報告し Phase 1 成立性の
  判定材料とする。DPI 変更・monitor 追加のいずれも環境的に
  不可能な場合は該当 sub-case を `NotRun`+
  `environment_blocked` で記録し、他 sub-case の実施は継続する
- **未保証範囲**: 3 台以上の monitor・異種 refresh rate/GPU
  adapter 混在・DisplayPort MST 等の特殊構成、RDP/リモート
  session 経由の構成変更、入力側座標変換（C2.2 が同一環境
  条件で検証）、GPU driver の monitor hot-plug 異常系
  （C3.10 と重複する部分を除く）
- **Requirement**: Required — ただし環境依存 sub-case
  （(b)〜(d)）は 2 台目 display（物理または virtual display
  driver/HDMI dummy plug）が用意できない場合、`NotRun`+
  再検証条件（2 台目 display が用意できた時点で Phase 1 該当
  sub-case を再実施）として記録し、`Deferred` 化や未保証範囲
  への退避は行わない。未検証のまま Phase 6 判定を行う場合は
  Conditionally Feasible/Infeasible の判定材料とし、monitor
  依存 property の保証を主張しない

## 6. Phase 2 — Interaction Fidelity（旧 P4・P5 + §5.8 補完）

対象 Property: §5.8 全項目。キーボード 1 種・parameter 1 件の
変化だけでは合格としない。実 OS 入力配送と合成イベント配送を
区別し、plugin 側に観測される意味論の一致を確認する。

### C2.1 — Input Relay 契約（§5.8 Input Relay 契約）

- **Property**: host→child の入力 relay が契約項目を満たす
- **独立 Oracle**: `test_editor` の input token（`f:`/`kd:`/`ku:`）
  が window title に記録される既存 oracle + wire verb
  （`SendGuiKey`/`SetGuiFocus`）の返り値・timeout・ack を照合
- **実行条件**: 共通条件 + 入力経路を (a) wire verb 合成
  (b) 実 OS 入力転送（focus 済み child window への `SendInput`/
  message 投稿）の 2 系統で実施・比較
- **Fixture**: `test_editor`
- **Positive Control**: floating attach の直接入力で token が
  記録されること
- **Negative Control**: stale generation・別 instance・timeout
  発火時に入力が誤配送/消失しないことを故障注入で確認
- **計測指標**: event ordering の一致率、input-to-display
  latency（§10）、ack/timeout 発生率、stale input rejection 率
- **合格条件**: 契約 8 項目（ordering/identity/target
  instance/surface generation/focus ownership/acknowledgement/
  stale rejection/timeout・cancellation）が定義通り動作し、
  合成と実 OS 入力で plugin 観測意味論が一致するか差異が
  記録される
- **中止条件**: どちらの入力経路でも plugin に入力が届かない
  場合は Phase 2 中止
- **未保証範囲**: IME composition・drag 中の OS modal loop・
  セキュリティ境界を跨ぐ入力（UIPI）・任意 plugin の独自入力
  処理
- **Requirement**: Required

### C2.2 — Mouse / Pointer Fidelity（§5.8）

- **Property**: 主要 mouse/pointer 操作が dock surface 上で
  plugin に忠実に届く
- **独立 Oracle**: `test_editor` の window title token + plugin
  側の記録（button/key token）+ dock pixel の反応差分
- **実行条件**: 共通条件 + C2.1 で選定した入力経路。
  monitor 間移動・DPI 混在環境での座標変換 sub-case は C1.7
  (b)〜(d) と同一の環境条件を再利用する
- **Fixture**: `test_editor`
- **Positive Control**: floating attach での同一操作列
- **Negative Control**: dock 領域外・別 instance 上への誤配送が
  ないこと
- **計測指標**: 各操作の到達率、座標変換誤差（px）、DPI
  scaling・monitor 間移動・DPI 混在下での座標一致
- **合格条件**: click/double/right/hover/drag/wheel/pointer
  capture/dock 外継続 drag/modifier 付き操作/座標変換/DPI
  scaling/monitor 間移動・DPI 混在の各 sub-case が plugin
  観測で一致（未対応 sub-case は理由付きで個別記録）。
  monitor 間移動・DPI 混在の環境が用意できない場合、該当
  sub-case は `NotRun`+再検証条件として記録し Pass にしない
- **中止条件**: 基本 click/drag が成立しない場合は Phase 2 中止
- **未保証範囲**: 高頻度 hover・pressure/tilt 対応 device・
  touch/pen・plugin 独自 gesture（monitor 構成変更の入力側は
  上記 sub-case で扱う）
- **Requirement**: Required

### C2.3 — Keyboard Fidelity（§5.8）

- **Property**: keyboard 入力が忠実に届き host/plugin shortcut
  が衝突しない
- **独立 Oracle**: input token（`kd:`/`ku:`）+ key repeat 回数・
  modifier 状態の plugin 側観測 + host UI への漏洩確認
- **実行条件**: 共通条件 + dock focus 状態での key 送出
- **Fixture**: `test_editor`
- **Positive Control**: floating attach での同一 key 列
- **Negative Control**: host shortcut（例: アプリ終了キー）が
  dock focus 中に plugin へ誤配送/飲み込まれないこと
- **計測指標**: key down/up/repeat の到達率と順序、modifier
  保持、shortcut 衝突の発生有無
- **合格条件**: down/up/repeat/modifier/shortcut/text entry/
  focus 移動が成立し、host/plugin shortcut 競合が定義済み
  （どちらが優先か記録）
- **中止条件**: 基本 key down/up が届かない場合は Phase 2 中止
- **未保証範囲**: dead key・compose key・多重 keyboard
  layout・secure input field
- **Requirement**: Required

### C2.4 — Window / Popup Fidelity（§5.8）

- **Property**: plugin が生成する popup/window が dock surface
  との関係で定義済み挙動を持つ
- **独立 Oracle**: `EnumChildWindows`/window enumeration で popup
  HWND を追跡し、dock pixel・z-order・focus の観測と照合
- **実行条件**: 共通条件 + context menu/dropdown/tooltip/
  plugin popup/modal/modeless/file dialog/別 native window を
  それぞれ発生させる fixture 操作（`test_editor` が未対応の
  popup 種は専用 fixture 追加を検討 — Phase 1 実装時に判断）
- **Fixture**: `test_editor`（popup 非対応部分は拡張 fixture）
- **Positive Control**: floating attach で同じ popup が表示・
  操作できること
- **Negative Control**: popup が dock surface 外へ escape して
  orphan window 化しないこと、閉じた popup の HWND が残らない
  こと
- **計測指標**: popup の表示/位置/z-order/clip の正しさ、
  focus 復帰の正しさ、orphan window 数
- **合格条件**: 各 popup 種の挙動が定義・記録され、少なくとも
  context menu/dropdown/tooltip が dock 内で操作可能
- **中止条件**: modal dialog が dock 領域を block して host UI
  全体が応答しなくなる場合は方式制約として報告
- **未保証範囲**: OS file dialog・print dialog・plugin 独自の
  複雑 windowing・popup 内 popup
- **Requirement**: Required（ただし個別 popup 種の未対応は
  Deferred として人間承認を得て記録可）

### C2.5 — IME（§5.8）

- **Property**: IME composition・candidate window・確定/cancel・
  focus/IME context 整合性
- **独立 Oracle**: IME 変換中の文字列・candidate window の
  観測（OS IME API または pixel oracle）と plugin 側の受信文字列
- **実行条件**: 共通条件 + 日本語 IME 環境での文字入力
- **Fixture**: `test_editor`（text entry 対応範囲で）
- **Positive Control**: floating attach での同一 IME 操作
- **Negative Control**: host 側 IME との context 競合
- **計測指標**: composition の到達・確定/cancel の正しさ、
  candidate window の表示位置
- **合格条件**: composition→確定の文字列が plugin に正しく届く
  こと。初期 PoC で対象外とする場合は **Pass とせず** NotRun +
  `Deferred`（人間承認）+ Production 採用への影響を明記
- **中止条件**: —（単独中止なし）
- **未保証範囲**: hand-writing・音声 IME・複数 IME 同時・
  IME 対応 plugin 全般
- **Requirement**: Deferred 候補 — Phase 2 実施時に Required/
  Deferred を確定（初回は NotRun+Deferred 記録を既定）

### C2.6 — Accessibility（§5.8）

- **Property**: screen reader/UI Automation 等の a11y 到達範囲
- **独立 Oracle**: UI Automation/MSAA の object tree 走査で
  dock surface・child editor の a11y node が host から到達
  可能か観測
- **実行条件**: 共通条件 + NVDA/Narrator 等の実 a11y tool
- **Fixture**: `test_editor`
- **Positive Control**: floating attach での a11y 到達
- **Negative Control**: capture 経路が a11y tree を分断する
  ことの確認（pixel のみで semantic 情報がない場合の影響記録）
- **計測指標**: 到達可能な a11y node 数・role・name の一致度
- **合格条件**: 到達範囲が定義・記録される。満たせない場合は
  未検証範囲と Production 採用への影響を明記（Pass にしない）
- **中止条件**: —
- **未保証範囲**: 全 a11y 規格・第三者 AT 互換・plugin 独自
  a11y 実装
- **Requirement**: Deferred 候補 — 同上

### C2.7 — Focus Ownership（旧 P5）

- **Property**: dock click の focus 取得・host への focus 復帰・
  focus 盗聴/スタックがない
- **独立 Oracle**: `GetForegroundWindow`/focus event 記録 +
  `SetGuiFocus` wire verb の返り値 + host UI の focus 状態遷移
- **実行条件**: 共通条件 + dock 領域 click・host UI click・
  alt-tab を繰り返す
- **Fixture**: `test_editor` + host UI
- **Positive Control**: floating attach での focus 遷移
- **Negative Control**: dock 非 focus 時に child が key を
  受け取らないこと、host shortcut が child に漏れないこと
- **計測指標**: focus 遷移の正しさ、stuck focus の発生有無、
  focus 復帰 latency
- **合格条件**: dock↔host の focus が定義済み動作で往復し、
  盗聴・スタックがない
- **中止条件**: focus が host/dock 間で oscillate・stuck する
  場合は方式制約として報告
- **未保証範囲**: 複数 dock instance 同時 focus・OS modal
  中の focus・touch focus
- **Requirement**: Required

## 7. Phase 3 — Lifecycle / Isolation（旧 N1〜N9 + §5.9 補完）

対象 Property: §5.9 の独立 property 全項目 — Host Process 生存・
Host UI 応答・Audio 継続・Plugin Instance 状態・Editor Session
状態・Surface Resource 状態・Input Relay 状態・Cleanup 完了・
他 Plugin 非干渉。host 生存のみで Isolation Pass としない。
capture/input relay が child 応答を同期的に待って host UI/audio
を停止しないことを確認する。

### C3.1 — Plugin Process Crash（旧 N1）

- **Property**: child crash 時の host/audio/session/surface の
  defined failure 収束
- **独立 Oracle**: host process 生存確認 + audio oracle 継続 +
  session verdict（`InstanceFailed`/`Failed`）+ dock surface の
  defined failure 表示/除去 + orphan surface/window 数
- **実行条件**: 共通条件 + armed-fault `abort`/`exit` 注入
- **Fixture**: `test_fault`/`test_editor` armed-fault
- **Positive Control**: fault なしで session が正常 close する
- **Negative Control**: host 自身を crash させる対照（分離確認）
- **計測指標**: 各 property の継続/遷移、cleanup 完了時間、
  orphan 数
- **合格条件**: host 生存・audio 継続（または defined
  pass-through）・session が defined verdict・orphan なし
- **中止条件**: host process が道連れで落ちる場合は方式不成立
  として Phase 3 中止・報告
- **未保証範囲**: crash 時の未 flush state・GPU driver 起因の
  host 影響
- **Requirement**: Required

### C3.2 — Plugin Process Hang（旧 N2）

- **Property**: child hang 時に host UI が応答を保つ
- **独立 Oracle**: host UI の入力応答計測（click→応答 latency）+
  audio oracle 継続 + stale frame watchdog verdict +
  `request_deadline`/timeout の発火記録
- **実行条件**: 共通条件 + armed-fault `hang` 注入
- **Fixture**: `test_fault` armed-fault
- **Positive Control**: hang なしでの host UI 応答 latency
  baseline
- **Negative Control**: child hang 中に dock pixel が更新
  され続ける場合（stale frame 未検出）を確認
- **計測指標**: host UI 応答 latency（閾値: 人間が操作継続
  可能な範囲 — §10 の input-to-display とは別に host 応答
  ≤500ms を暫定基準）、audio 継続、stale frame 検出、watchdog
  verdict 発火
- **合格条件**: host UI が freeze せず、audio が継続または
  defined pass-through、stale frame の扱いが定義される
- **中止条件**: host UI が child hang に同期的に引きずられる
  場合は方式不成立として報告
- **未保証範囲**: hang が GPU/driver 経由で host を巻き込む
  場合・hang 中の input relay 滞留
- **Requirement**: Required

### C3.3 — Editor Thread Hang（§5.9 補完 Case）

- **Property**: plugin の editor/UI thread のみの hang が
  DSP/audio を止めない
- **独立 Oracle**: editor thread hang 注入（armed-fault の
  editor 限定 mode、なければ fixture 拡張）中に audio oracle・
  host UI 応答・dock pixel stale を観測
- **実行条件**: 共通条件 + editor thread のみ hang
- **Fixture**: `test_editor` 拡張または `test_fault` editor mode
- **Positive Control**: process hang（C3.2）との対比で、editor
  hang がより限定的影響であることを確認
- **Negative Control**: editor hang が audio callback を
  停止させる場合の検出
- **計測指標**: audio 継続、host UI 応答、dock pixel 更新停止
  の検出、session verdict
- **合格条件**: audio 継続・host UI 応答・dock surface が
  defined stale/failure に遷移
- **中止条件**: editor hang が process 全体を hang させる
  場合は fixture が editor-only hang を再現できていないため
  fixture を修正
- **未保証範囲**: plugin が editor/audio thread を共有する
  実装・thread affinity の強い plugin
- **Requirement**: Required

### C3.4 — Editor Open Failure（旧 N3）

- **Property**: `OpenGui` 失敗時の defined `Err` 収束
- **独立 Oracle**: `OpenGui{Docked}` の返り値 + session
  `Failed{cause}` + audio/他 session 非波及
- **実行条件**: 共通条件 + editor open を失敗させる fixture
  （open 失敗 mode）
- **Fixture**: `test_fault` open-failure mode
- **Positive Control**: 正常 open の成功系
- **Negative Control**: open 失敗が audio instance を道連れに
  しないこと
- **計測指標**: error kind・session verdict・波及範囲
- **合格条件**: defined `Err` → `Failed{cause}` 収束、波及なし
- **中止条件**: —
- **未保証範囲**: open 失敗の多様な原因（権限・resource 枯渇）
- **Requirement**: Required

### C3.5 — Parent Surface 消失 / Dock 領域再生成（旧 N4 + §5.9 補完）

- **Property**: dock 領域 destroy/再生成で surface lease が
  再取得または defined detach され、stale generation frame が
  表示されない
- **独立 Oracle**: dock surface の destroy→recreate を実行し、
  旧 generation の frame が新 surface に出ないこと・lease の
  再取得/解放を記録
- **実行条件**: 共通条件 + dock region の破棄・再生成・host
  window resize を実施
- **Fixture**: `test_editor` + host UI dock region
- **Positive Control**: 破棄なしでの通常表示
- **Negative Control**: 旧 generation frame の混入検出
- **計測指標**: lease 再取得成功率、stale frame 表示回数、
  orphan surface 数
- **合格条件**: defined detach/再 attach に収束し stale frame
  が表示されない
- **中止条件**: 旧 surface が新 surface に重なって残る場合は
  resource leak として Fail
- **未保証範囲**: host window 自体の close・OS session 切断
- **Requirement**: Required

### C3.6 — Stale Lease / Generation / Input / HWND 再利用（旧 N5 + §5.9 補完）

- **Property**: 旧 generation の surface frame・input が新 surface
  へ誤配送されず、HWND 再利用を誤認しない
- **独立 Oracle**: generation token と HWND の対応を記録し、
  detach→reattach 直後の frame/input が新旧を正しく区別する
  ことを確認。別 window への HWND 再利用を故意に発生させて
  誤認しないことを検証
- **実行条件**: 共通条件 + rapid detach/attach・window 破棄
  後の HWND 再利用
- **Fixture**: `test_editor` + 無関係 window（HWND 再利用源）
- **Positive Control**: 通常の generation 進行
- **Negative Control**: 旧 generation input を故意に送って
  新 surface が拒否すること
- **計測指標**: 誤配送回数、stale frame 表示、HWND 誤認数
- **合格条件**: 誤配送・誤認が 0 件または defined rejection
- **中止条件**: —
- **未保証範囲**: OS が HWND を高速再利用する特殊状況・
  session 跨ぎの generation
- **Requirement**: Required

### C3.7 — Detach Failure（旧 N6）

- **Property**: surface detach 失敗時の defined verdict と
  resource 後始末
- **独立 Oracle**: detach を失敗させる注入（lease 強制切断・
  child 無応答中の detach）で session verdict・resource 残存を
  観測
- **実行条件**: 共通条件 + detach 失敗注入
- **Fixture**: `test_editor` + fault 注入
- **Positive Control**: 正常 detach
- **Negative Control**: detach 失敗後に child window・surface・
  lease が残らないこと
- **計測指標**: verdict、残存 resource 数、後始末完了時間
- **合格条件**: defined verdict に収束し resource が残らない
- **中止条件**: —
- **未保証範囲**: detach 中の OS クラッシュ・driver reset
- **Requirement**: Required

### C3.8 — Close 中の異常終了（旧 N7 + §5.9 補完）

- **Property**: close verb 実行中・resize 中・popup 表示中の
  child 異常終了で host が defined failure に収束する
- **独立 Oracle**: 各 timing で crash/exit を注入し、host 生存・
  session verdict・resource cleanup を観測
- **実行条件**: 共通条件 + (a) close 中 (b) resize 中
  (c) popup 表示中 の 3 timing で fault 注入
- **Fixture**: `test_fault` armed-fault
- **Positive Control**: 異常なし close/resize/popup close
- **Negative Control**: host が中途半端な session 状態を保持
  しないこと
- **計測指標**: 各 timing の verdict・cleanup・orphan
- **合格条件**: 全 timing で defined failure 収束・resource
  cleanup
- **中止条件**: —
- **未保証範囲**: 複数同時 fault・fault の連鎖
- **Requirement**: Required

### C3.9 — Unsupported Capability / 明示 Fallback（旧 N8・N9）

- **Property**: `GUI_DOCKED` 未広告 child への `OpenGui{Docked}`
  が wire v15 gate で typed `Unsupported`、`open_or_degrade` が
  `Degraded{Floating}`+`OpenOutcome::Degraded` を返す
- **独立 Oracle**: wire verb の返り値型・`OpenOutcome`・
  session verdict を直接観測（既存 pin の regression 確認）
- **実行条件**: 共通条件 + `GUI_DOCKED` を広告しない runner
  （production runner 既定）
- **Fixture**: production `l1-runner`（`GUI_DOCKED` 未広告）
- **Positive Control**: `GUI_DOCKED` 広告 runner での docked
  open 成功系（PoC shim）
- **Negative Control**: `Degraded` を docked Pass に数えない
  ことの記録確認（§5.13）
- **計測指標**: error kind・OpenOutcome・Runtime Outcome の
  3 軸記録
- **合格条件**: typed `Unsupported`・明示 fallback が定義通り・
  **Verification Verdict=Pass でも Runtime Outcome=Degraded で
  Native Dock 未達として記録**
- **中止条件**: —
- **未保証範囲**: 広告後の実 docked open 失敗系（C1.x で扱う）
- **Requirement**: Required

### C3.10 — Capture 停止 / Device Loss / GPU Resource Loss（§5.9 補完 Case）

- **Property**: capture 経路の障害（frame 停止・capture device
  喪失・GPU resource 喪失）で dock surface が defined failure
  に遷移し host/audio が継続する
- **独立 Oracle**: WGC session の frame 停止検出・device removed
  event・`DEVICE_REMOVED`/`DXGI_ERROR_DEVICE_REMOVED` 系の
  observer 記録 + dock pixel の最終状態 + audio oracle
- **実行条件**: 共通条件 + (a) capture session 強制停止
  (b) GPU device 喪失を模擬（可能な範囲で実 device reset または
  fault 注入）
- **Fixture**: `test_editor` + capture 実装の fault hook
- **Positive Control**: 正常 capture 継続
- **Negative Control**: capture 停止後に dock が永久に古い
  frame を表示し続けないこと（stale frame 検出）
- **計測指標**: stale frame 検出時間、defined failure への遷移、
  host/audio 継続
- **合格条件**: defined failure/Unavailable に遷移し stale
  frame が残らない
- **中止条件**: GPU device 喪失の再現が環境的に不可能な場合は
  `NotRun`+理由記録（Pass にしない）
- **未保証範囲**: 実 GPU driver reset・TDR 後の復帰・複数
  adapter 構成
- **Requirement**: Required（device loss 部分は環境次第で
  NotRun 記録可）

### C3.11 — Host 側 Window 終了（§5.9 補完 Case）

- **Property**: host window が close された際に child editor・
  capture・input relay・session が defined cleanup される
- **独立 Oracle**: host window close → child process・surface・
  capture session・lease の残存確認
- **実行条件**: 共通条件 + host window close を docked open
  中に実行
- **Fixture**: `test_editor` + host window
- **Positive Control**: docked でない状態での host close
- **Negative Control**: child process・capture session・
  surface lease の orphan がないこと
- **計測指標**: cleanup 完了時間、orphan 数（process/window/
  lease/generation）
- **合格条件**: 全 resource が defined cleanup され orphan 0
- **中止条件**: —
- **未保証範囲**: host crash（kill -9 相当）・OS shutdown 中の
  終了
- **Requirement**: Required

### C3.12 — Reopen / Reattach（§5.9 補完 Case）

- **Property**: close→reopen・detach→reattach で editor state・
  surface・generation が正しく再構成される
- **独立 Oracle**: `SaveState`/`RestoreState` の byte/identity
  oracle + surface lease の新 generation + pixel の再表示
- **実行条件**: 共通条件 + open→close→reopen・detach→reattach
  を複数回実施
- **Fixture**: `test_editor`
- **Positive Control**: 単発 open/close
- **Negative Control**: 前回 session の surface/input が
  新 session に混入しないこと
- **計測指標**: state 復元の一致、generation 進行、pixel 再表示
  までの時間
- **合格条件**: state 整合・orphan なし・新 generation で
  正常動作
- **中止条件**: —
- **未保証範囲**: crash 後の reopen・state 非対応 plugin
- **Requirement**: Required

### C3.13 — 複数 Instance 間の誤配送 / 他 Plugin 非干渉（§5.9 補完 Case）

- **Property**: 複数 instance 同時 docked 時に surface・input・
  capture が instance 間で誤配送されず、他 plugin の session・
  audio に干渉しない
- **独立 Oracle**: 2 つの `test_editor` instance を同時 docked
  open し、各々の window title token・pixel・input token を
  分離して観測。片方の fault が他方へ波及しないことを確認
- **実行条件**: 共通条件 + 2 instance 同時 docked・片方に
  fault 注入
- **Fixture**: `test_editor` ×2（同一または別 artifact）
- **Positive Control**: 単一 instance の正常系
- **Negative Control**: instance A の input が instance B に
  届かないこと、A の crash が B の audio/session を止めない
  こと
- **計測指標**: 誤配送回数、波及範囲、各 instance の独立性
- **合格条件**: 誤配送 0・非干渉が確認される
- **中止条件**: —
- **未保証範囲**: 3 以上の instance・異種 plugin 混在・
  Bundled/Dedicated isolation 違い
- **Requirement**: Required

## 8. Phase 4 — Performance / RT Non-interference（§5.10）

対象 Property: capture/composition 負荷が既存 audio 処理へ
影響しないこと。比較は同一 Hardware・Audio 設定・Fixture・
Plugin Instance 条件で Baseline（editor closed）/ Floating
（既存 L1 floating）/ C2（capture+composition）の 3 者で行う。
平均値だけでなく分位点・最悪値を記録する。RT 契約の保証と
観測性能を混同せず、単一環境の測定で全 hardware の hard RT
保証を主張しない。

### C4.1 — 比較 Harness の成立性

- **Property**: 3 条件が同一条件で比較可能な形で計測できる
- **独立 Oracle**: 各条件で同じ fixture・instance・audio block
  列を流し、計測環境（hardware/audio 設定/build profile）を
  `environment` に記録。条件間で計測系が同一であることを
  確認
- **実行条件**: 共通条件 + Baseline/Floating/C2 を順に実行
- **Fixture**: `test_editor` + production audio 経路
- **Positive Control**: Floating（既存経路）が正常動作
- **Negative Control**: 条件間で audio block 列・instance
  条件が一致していることの照合
- **計測指標**: 条件識別子・計測環境の完全性
- **合格条件**: 3 条件が同一 fixture/instance/hardware で
  計測される
- **中止条件**: 条件間で fixture が異なる場合は計測無効として
  やり直し
- **未保証範囲**: —
- **Requirement**: Required

### C4.2 — Audio Deadline / Xrun への影響

- **Property**: C2 の capture/composition/input 負荷が audio
  callback deadline・xrun に影響しない
- **独立 Oracle**: audio callback duration 分布（p50/p95/p99/
  max）・deadline miss 回数・xrun/underrun カウンタを Baseline/
  Floating/C2 で比較。`mise run test-rt` の rt_* no-alloc 契約が
  変わらず Pass することも確認
- **実行条件**: 共通条件 + C2 負荷（capture+compose+input
  連続）を掛けた状態で audio を定常駆動
- **Fixture**: `test_editor` + production audio 経路
- **Positive Control**: Baseline（editor closed）での audio
  deadline/xrun 基準値
- **Negative Control**: 意図的に CPU 負荷を掛けて xrun が
  検出されること（計測系の有効性確認）
- **計測指標**: audio callback duration・deadline miss・
  xrun/underrun（§10 閾値と照合）
- **合格条件**: C2 の deadline miss/xrun が Baseline/Floating
  比で増加しない（§10: 追加 miss = 0 を暫定基準）
- **中止条件**: C2 で audio deadline miss/xrun が Baseline
  比で増加した場合は RT 非干渉 Fail — Phase 4 中止・報告
- **未保証範囲**: 実デバイスの buffer size 依存・driver 固有
  scheduling・長時間 soak での drift
- **Requirement**: Required

### C4.3 — Capture Latency / Input-to-display / Frame Drop

- **Property**: capture・compose・input relay の latency と
  frame drop が許容基準内
- **独立 Oracle**: C1.3/C2.1 と同じ latency 計測 + frame
  interval 分布・drop 検出
- **実行条件**: 共通条件 + 定常負荷 60 秒以上
- **Fixture**: `test_editor`
- **Positive Control**: host 直接描画の latency baseline
- **Negative Control**: capture 停止時に frame が更新されない
  こと（stale との区別）
- **計測指標**: capture latency・input-to-display latency・
  frame drop 率（§10 閾値と照合）
- **合格条件**: 全指標が §10 暫定許容基準内
- **中止条件**: 閾値を恒常的に超過する場合は該当 property を
  Fail として記録
- **未保証範囲**: plugin 固有の描画頻度・高 refresh rate
  display・multi-monitor 性能条件（機能正しさは C1.7、性能
  計測の multi-monitor 条件は別途判断）
- **Requirement**: Required

### C4.4 — CPU / GPU / Memory / Leak

- **Property**: capture+composition の resource 負荷が許容範囲で
  leak がない
- **独立 Oracle**: process tree CPU 使用率・GPU 使用率
  （performance counter/ETW）・working set/private bytes・
  handle/GPU texture 数を Baseline/Floating/C2 で比較。30 分
  soak 後の close で baseline へ戻ることを確認
- **実行条件**: 共通条件 + 各条件で定常 30 分 soak + close
- **Fixture**: `test_editor`
- **Positive Control**: Floating の resource 使用量 baseline
- **Negative Control**: soak 中の単調増加（leak）の検出
- **計測指標**: CPU/GPU/memory の delta・増加率・close 後の
  残存（§10 閾値と照合）
- **合格条件**: resource delta が閾値内・soak で有界・close
  後に baseline 回復
- **中止条件**: 単調増加が閾値を超える leak を検出した場合は
  Fail
- **未保証範囲**: 長時間（時間〜日単位）運用・複数 instance
  同時・plugin 固有の memory 使用
- **Requirement**: Required

### C4.5 — Resize / Input 連続 / 複数 Editor 負荷（§5.10 補完）

- **Property**: resize 連続・input 高頻度・複数 editor 同時
  表示時の負荷が許容範囲
- **独立 Oracle**: C4.4 と同じ resource 計測 + 各負荷パターン
  中の latency/drop
- **実行条件**: 共通条件 + (a) 連続 resize (b) input 連打
  (c) 2 instance 同時 docked の 3 パターン
- **Fixture**: `test_editor` ×1〜2
- **Positive Control**: 無負荷時の baseline
- **Negative Control**: 負荷パターンで audio deadline miss/
  xrun が出ないこと
- **計測指標**: 各負荷時の CPU/GPU/memory/latency/drop/
  audio deadline
- **合格条件**: 全負荷パターンで閾値内・audio 影響なし
- **中止条件**: —
- **未保証範囲**: 4 以上の同時 editor・外部 capture 負荷との
  競合
- **Requirement**: Required

## 9. Phase 5 — ABI 横断成立性（§5.11、VST3 成立後）

VST3 PoC 成功後に CLAP へ展開する。VST3 の成功を CLAP の成功に
転用しない。正規 ABI test plugin で検証できる共通契約を優先し、
市販 plugin は初回必須としない（test plugin 成功が任意 plugin
の完全互換を保証しないことを明記）。

### C5.1 — CLAP Core（instance/lifecycle/capture/state/RT）

- **Property**: CLAP の instance identity・editor lifecycle・
  capture・resize・state 整合・crash/hang isolation・RT 非干渉
- **独立 Oracle**: C1.x/C3.x と同じ oracle を CLAP fixture に
  適用。CLAP 固有の `clap_plugin_gui`/`clap.ext.gui`・3 handle
  構造が adapter 経由で正しく動くことを確認
- **実行条件**: 共通条件 + `test_editor`（CLAP）fixture
- **Fixture**: `ruviform-plugin-test-clap` `test_editor`
- **Positive Control**: CLAP floating attach の既存成立
- **Negative Control**: VST3 と同じ fault/負荷条件での独立
  検証（VST3 結果の転用禁止）
- **計測指標**: C1.x/C3.x/C4.x と同じ指標を CLAP で独立計測
- **合格条件**: CLAP 独自に全必須 property が成立
- **中止条件**: CLAP adapter または `clap.ext.gui` が未対応で
  fixture が起動しない場合は `NotRun`+理由記録
- **未保証範囲**: CLAP extension 非搭載 plugin・VST3 との
  機能差分・GUI framework 差異
- **Requirement**: Required（VST3 Phase 1〜4 成立が前提）

### C5.2 — CLAP Interaction Fidelity（input/focus/popup）

- **Property**: CLAP editor での input relay・focus・popup が
  VST3 と同等の契約を満たす
- **独立 Oracle**: C2.x と同じ oracle を CLAP fixture に適用
- **実行条件**: 共通条件 + C2.1〜C2.7 の CLAP 版
- **Fixture**: `ruviform-plugin-test-clap` `test_editor`
- **Positive Control**: CLAP floating attach での同一操作
- **Negative Control**: VST3 で Pass した sub-case が CLAP で
  暗黙 Pass にならないこと
- **計測指標**: C2.x と同じ指標を CLAP で独立計測
- **合格条件**: CLAP 独自に input/focus/popup が成立
- **中止条件**: —
- **未保証範囲**: CLAP GUI extension の実装差・framework 固有
  windowing
- **Requirement**: Required（VST3 Phase 2 成立が前提）

## 10. 性能の暫定許容基準

計測だけでなく暫定的な許容基準を定める。**既存 RT・性能契約が
存在する場合はそれを優先する**（`mise run test-rt` の rt_*
no-alloc 契約・`bench-frozen*` の正規化 wall/xrun gate 慣行）。
新規閾値には対象 Hardware・測定条件・設定根拠を記録し、
**測定結果に合わせた事後的閾値変更・Pass 昇格は禁止**。

### 10.1 対象 Hardware・測定条件（暫定基準案）

| 項目 | 暫定基準 |
| --- | --- |
| OS | Windows 11 x64（build を evidence に記録） |
| CPU | 8 core x64 以上の実機（型番を記録） |
| GPU | WGC 対応 discrete GPU（型番を記録） |
| Display | 1920×1080 @ 60Hz 単一 monitor・DPI 100% |
| Audio | WASAPI shared mode 48kHz・buffer 256〜512（実設定を記録） |
| Build | `--release` |
| Fixture | `test_editor`（VST3）のみ。実デバイス audio・市販 plugin なし |
| 負荷条件 | 定常 60 秒 soak（latency 系）・30 分 soak（leak 系） |

### 10.2 暫定許容基準

| 指標 | 暫定閾値 | 設定根拠 |
| --- | --- | --- |
| Capture frame rate | p50 ≥ 30 fps、p5 ≥ 24 fps（1080p surface 定常時） | interactive editor の「live」下限。WGC は通常 vsync 基準 60fps を供給し、30fps は保守的な成立判定線 |
| Frame latency（child paint → dock present） | p95 ≤ 100 ms、max ≤ 250 ms | WGC frame 到着 + DComp present で通常 1〜3 vsync（16〜50ms）。PoC は成立性判定であり polish ではないため保守的上限を設定。実用目標は別途 production 決裁 |
| Input-to-display latency | p95 ≤ 150 ms（click→可視反応）、keyboard echo p95 ≤ 100 ms | 人間が「反応した」と知覚する上限の保守値。IME/変換中は対象外 |
| Frame drop | ≤ 5%（frame interval の 2 倍超過を drop と定義、定常 60 秒中） | 一時的 hitch を許容しつつ系統的な飢餓を検出 |
| CPU（C2 − Floating の delta） | 平均 ≤ 1 core の 10%、p95 ≤ 15% | capture+compose は非 RT thread で動く設計。1 core の 10% は体感に影響しない保守値 |
| GPU（C2 − Floating の delta） | ≤ +10 percentage points（1080p60 時） | compositor copy + texture upload の上限目安 |
| GPU/CPU Memory | steady-state ≤ +256 MB vs Floating。30 分 soak で warmup 後の増加 < 5%。close 後 baseline ±32 MB | capture staging texture + buffer の予算。close 後回復で leak を検出 |
| Audio callback duration | p99 ≤ Baseline p99 + 10%（同一 instance/hardware） | 既存 RT 契約優先。絶対値ではなく Baseline 比の退行を閾値とする |
| Audio deadline miss / Xrun / Underrun | C2 の追加 miss/xrun = 0（Baseline/Floating 比） | C2 起因の追加 miss は 0 を要求。device 側 xrun は別記録 |
| Resource cleanup | close/detach/crash 後に HWND・surface lease・generation・child process・GPU texture が baseline へ回復（process/lease は ±0、handle 数 ±5%） | orphan-free の定量化。N 系列 case の cleanup と連動 |
| Host UI 応答（child hang 中） | ≤ 500 ms（暫定） | hang 中も人間が host を操作継続できる最低限の応答性 |

### 10.3 閾値の運用規則

- 閾値は Phase 1 初回実行**前**に本書で確定したものを使う
- 測定結果を見て閾値を変更する場合は、変更理由・新根拠・
  影響範囲を記録し人間の承認を得る。変更なしに Pass へ
  昇格させない
- 閾値超過は Fail ではなく「要件未達の証拠」として正直に
  記録し、Conditionally Feasible/Infeasible の判定材料とする
- 単一環境の測定値で全 hardware の保証を主張しない

## 11. fail-fast / 中止条件の全体規則

- Phase 1 の C1.1〜C1.3 が不成立なら後続 Phase へ機械的に
  進まない（§5.7 Phase 1 終了条件）
- 各 Phase 内でも fail-fast: 主要 property が Fail した場合は
  その Phase の残り case を実施する意味があるか個別判断し、
  実施しない場合は理由を記録
- `environment_blocked`（headless・非対話 session・必要
  hardware 不在）は `NotRun` として正直に記録し Pass を
  偽装しない
- host process が PoC 起因で crash する等の重大事故は即時
  中止して報告
- C2 が不成立でも Option A/B/C1/D への回帰判断は人間の設計
  決裁に委ね、本 PoC 担当が方式を確定しない（§5.12）

## 12. 未保証範囲・残存リスク（PoC 全体）

- **市販 plugin 互換性**: test plugin 成功は任意 plugin の
  完全互換を保証しない。非標準 render・hardware-accelerated
  surface・独自 windowing・extension 差の plugin は別途評価
- **IME/Accessibility**: Deferred の場合は未検証範囲として
  Production 採用への影響を明記。Pass にしない
- **OS 範囲**: Phase 1〜4 は Windows のみ。macOS（ScreenCaptureKit）
  ・Linux（PipeWire）は別 PoC。Windows 成功を他 OS へ転用しない
- **ABI 範囲**: VST3 成功を CLAP へ転用しない。CLAP は独立検証
- **製品意味論**: §5.5 の 8 概念（Native Editor/Live Surface/
  Composited Surface/Input Relay/Native Window Embedding/
  Interactive Remote Editor/Floating Editor/Generic Parameter
  Editor）の区別を維持し、Live Surface 表示だけで Native Dock
  全要求達成としない
- **長期運用**: 単発 PoC の性能・leak 計測は長期運用の保証に
  ならない
- **Monitor 構成変更環境**: C1.7 の monitor 追加/削除・DPI
  混在・monitor 間移動 sub-case（および C2.2 の入力側対応
  sub-case）は 2 台目 display（物理または virtual display
  driver/HDMI dummy plug）を要する。検証環境で用意できない
  場合は `NotRun`+再検証条件として記録し、未保証範囲へ退避
  しない。これらが未検証のまま Phase 6 判定を行う場合、
  Production 採用判断では Conditionally Feasible/Infeasible
  の材料とし、monitor 依存 property の保証を主張しない
- **security**: capture 経路の権限・input relay のなりすまし・
  別 process の window への入力注入の security 境界は本 PoC
  の主対象外だが、Production 化前に別途評価が必要

## 13. Phase 6 判定への入力（§5.12）

PoC 完了後、以下のいずれかの判定を提出する。これらは Architecture
採用判断の分類であり個別テストの Verdict とは別に管理する。

| 判定 | 意味 |
| --- | --- |
| Feasible | 必須 Property の成立性が確認された |
| Conditionally Feasible | 明示的な制約・残件付きで成立 |
| Infeasible | 必須 Property を満たせない |
| Inconclusive | 必要な検証環境・証跡が不足 |

報告には以下を含める（§5.12）: 検証済み Property・未達
Property・OS/ABI 別成立性・Input Fidelity・Window Lifecycle・
Crash/Hang isolation・Performance・RT 安全性・Plugin 互換性・
Production 化に必要な変更・Wire Protocol への影響・Synvelis
統合への影響・AudioLens への影響・残留リスク・推奨する採否・
代替方式へ移行する条件。

C2 が成立しない場合は Option A/B/C1/D との比較に戻り、別方式
の採用を実装担当の判断だけで確定しない。
